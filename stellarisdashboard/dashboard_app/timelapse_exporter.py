import dataclasses
import datetime
import io
import logging
import queue
import threading
from collections import defaultdict
from typing import Tuple, Optional

import tqdm
from PIL import Image

from stellarisdashboard import config, datamodel
from stellarisdashboard.dashboard_app.visualization_data import (
    GalaxyMapData,
    get_color_vals,
)

logger = logging.getLogger(__name__)


def _pyplot():
    """matplotlib (and networkx) take ~75 MB and are only needed while exporting, so they are imported
    on first use instead of at startup."""
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    return plt


@dataclasses.dataclass(frozen=True)
class TimelapseRequest:
    """A single queued timelapse export."""

    game_id: str
    width: int
    height: int
    dpi: int
    start_date: int
    end_date: int
    step_days: int
    tl_duration: int
    export_gif: bool
    export_webp: bool
    export_frames: bool


class TimelapseExportQueue:
    """Serializes timelapse exports onto a single background worker thread.

    Exports are long-running (minutes) and drive matplotlib's global pyplot
    state, so running them off the request thread keeps the web server
    responsive, and running at most one at a time avoids concurrent pyplot use.
    """

    def __init__(self):
        self._queue: "queue.Queue[TimelapseRequest]" = queue.Queue()
        self._lock = threading.Lock()
        self._worker: Optional[threading.Thread] = None
        # jobs submitted but not yet finished (queued + the one running)
        self._active = 0

    def submit(self, request: TimelapseRequest) -> int:
        """Enqueue an export. Returns how many jobs are ahead of it
        (0 means it will start immediately)."""
        with self._lock:
            ahead = self._active
            self._active += 1
            self._queue.put(request)
            self._ensure_worker_locked()
        return ahead

    def _ensure_worker_locked(self):
        if self._worker is None or not self._worker.is_alive():
            self._worker = threading.Thread(
                target=self._run, name="timelapse-exporter", daemon=True
            )
            self._worker.start()

    def _run(self):
        while True:
            request = self._queue.get()
            try:
                self._process(request)
            except Exception:
                logger.exception(
                    f"Timelapse export failed for game {request.game_id}"
                )
            finally:
                self._queue.task_done()
                with self._lock:
                    self._active -= 1

    def _process(self, request: TimelapseRequest):
        exporter = TimelapseExporter(
            request.game_id, request.width, request.height, request.dpi
        )
        exporter.create_timelapse(
            start_date=request.start_date,
            end_date=request.end_date,
            step_days=request.step_days,
            tl_duration=request.tl_duration,
            export_gif=request.export_gif,
            export_webp=request.export_webp,
            export_frames=request.export_frames,
        )


# Module-level singleton: one worker process-wide, so all exports serialize.
export_queue = TimelapseExportQueue()


class TimelapseExporter:
    def __init__(self, game_id, width=16, height=16, dpi=100):
        self.game_id = game_id
        self.galaxy_map_data = GalaxyMapData(game_id=game_id)
        self.galaxy_map_data.initialize_galaxy_graph()
        self._ts = datetime.datetime.now()

        self.width = width
        self.height = height
        self.dpi = dpi

    def create_timelapse(
        self,
        start_date: int,
        end_date: int,
        step_days: int,
        tl_duration: int,
        export_gif: bool,
        export_webp: bool,
        export_frames: bool,
        x_range: Optional[Tuple[float, float]] = None,
        y_range: Optional[Tuple[float, float]] = None,
    ):
        if not any([export_gif, export_webp, export_frames]):
            logger.info("Nothing to do, cancelling timelapse")
            return
        self._ts = datetime.datetime.now()

        frames_path = (
            config.CONFIG.base_output_path / f"galaxy-timelapse/{self._timelapse_id()}/"
        )

        if export_frames:
            logger.info(f"Exporting timelapse frames to {frames_path}")
        if export_gif or export_webp:
            logger.info(f"Exporting animated image")

        export_days = self._day_list(start_date, end_date, step_days)
        frames = []
        for i, day in enumerate(tqdm.tqdm(export_days)):
            frame = self.draw_frame(day, x_range, y_range)
            if export_gif or export_webp:
                frames.append(frame)
            if export_frames:
                frames_path.mkdir(parents=True, exist_ok=True)
                frame.save(
                    frames_path / f"{datamodel.days_to_date(day)}.png",
                    format="png",
                    dpi=(self.dpi, self.dpi),
                    optimize=True,
                )
        if export_gif:
            path = self.output_file("gif")
            logger.info(f"Exporting timelapse gif to {path}")
            frames[0].save(
                path,
                save_all=True,
                append_images=frames[1:],
                duration=tl_duration,
                loop=0,
                optimize=True,
            )
        if export_webp:
            path = self.output_file("webp")
            logger.info(f"Exporting timelapse webp to {path}")
            frames[0].save(
                path,
                save_all=True,
                append_images=frames[1:],
                duration=tl_duration,
                loop=0,
                method=4,
                lossless=True,
                quality=80,
            )
        logger.info("Exports complete.")

    def _day_list(self, start_date, end_date, step_days):
        export_days = list(range(start_date, end_date, step_days))
        if export_days[-1] != end_date:
            export_days.append(end_date)
        return export_days

    def output_file(self, ext="gif") -> str:
        out_dir = config.CONFIG.base_output_path / "galaxy-timelapse"
        out_dir.mkdir(parents=True, exist_ok=True)
        return str((self._output_dir() / f"{self._timelapse_id()}.{ext}").absolute())

    def _output_dir(self):
        out_dir = config.CONFIG.base_output_path / "galaxy-timelapse"
        out_dir.mkdir(parents=True, exist_ok=True)
        return out_dir

    def _timelapse_id(self):
        ts = self._ts.strftime("%Y-%m-%d-%H%M%S")
        return f"{self.game_id}-{ts}"

    def rgb(self, country_key):
        r, g, b = get_color_vals(self.game_id, country_key)
        return r / 255.0, g / 255.0, b / 255.0

    def draw_frame(
        self,
        day: int,
        x_range: Optional[Tuple[float, float]],
        y_range: Optional[Tuple[float, float]],
    ) -> Image:
        import networkx as nx

        plt = _pyplot()
        self.galaxy_map_data.update_graph_for_date(day)
        nx_galaxy = self.galaxy_map_data.galaxy_graph

        fig = plt.figure(figsize=(self.width, self.height))
        ax = fig.add_subplot(111)
        if x_range:
            ax.set_xlim(*x_range)
        if y_range:
            ax.set_ylim(*y_range)

        nx.draw(
            nx_galaxy,
            ax=ax,
            pos={node: nx_galaxy.nodes[node]["pos"] for node in nx_galaxy.nodes},
            node_color=[
                self.rgb(nx_galaxy.nodes[node]["country"]) for node in nx_galaxy.nodes
            ],
            edge_color=[
                self.rgb(nx_galaxy.edges[e]["country"]) for e in nx_galaxy.edges
            ],
            with_labels=False,
            font_weight="bold",
            node_size=10,
            width=0.5,
        )
        fig.set_facecolor("k")

        self._draw_systems(ax)

        ax.text(
            0.05,
            0.05,
            datamodel.days_to_date(day),
            color="white",
            fontfamily="monospace",
            transform=ax.transAxes,
        )

        buf = io.BytesIO()
        fig.savefig(buf, format="png", dpi=self.dpi)
        plt.close(fig)
        buf.seek(0)
        return Image.open(buf)

    def _draw_systems(self, ax):
        _pyplot()
        import matplotlib.patches
        import matplotlib.patheffects as path_effects
        from matplotlib.collections import PatchCollection

        nx_graph = self.galaxy_map_data.galaxy_graph
        systems_by_country = defaultdict(lambda: defaultdict(int))
        country_border_ridges = defaultdict(set)
        country_border_ridges[GalaxyMapData.UNCLAIMED] |= nx_graph.graph[
            "system_borders"
        ].get(GalaxyMapData.ARTIFICIAL_NODE, set())

        polygon_patches = []
        for node in nx_graph:
            country = nx_graph.nodes[node]["country"]
            nodecolor = (
                self.rgb(country) if country != GalaxyMapData.UNCLAIMED else (0, 0, 0)
            )

            systems_by_country[country]["x"] += nx_graph.nodes[node]["pos"][0]
            systems_by_country[country]["y"] += nx_graph.nodes[node]["pos"][1]
            systems_by_country[country]["count"] += 1
            systems_by_country[country]["color"] = nodecolor
            systems_by_country[country]["name"] = nx_graph.nodes[node]["country_name"]

            shape = nx_graph.nodes[node]["shape"]
            if len(shape[0]) >= 3:
                polygon_patches.append(
                    matplotlib.patches.Polygon(
                        list(zip(*shape)),
                        fill=True,
                        facecolor=nodecolor,
                        alpha=0.2,
                        linewidth=0,
                    )
                )
            country_border_ridges[country] |= nx_graph.graph["system_borders"].get(
                node, set()
            )

        ax.add_collection(PatchCollection(polygon_patches, match_original=True))

        for country, avg_pos in systems_by_country.items():
            if country != GalaxyMapData.UNCLAIMED:
                x = avg_pos["x"] / avg_pos["count"]
                position = avg_pos["y"] / avg_pos["count"]
                ax.text(
                    x,
                    position,
                    avg_pos["name"],
                    color="white",
                    size="medium",
                    ha="center",
                    path_effects=[path_effects.withStroke(linewidth=2, foreground="black")],
                )

        for x_values, y_values in self.galaxy_map_data.get_country_border_ridges(
            country_border_ridges
        ):
            ax.plot(
                x_values,
                y_values,
                linewidth=0.75,
                color="w",
                alpha=1,
            )
