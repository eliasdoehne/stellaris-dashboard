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
from stellarisdashboard.dashboard_app import galaxy_payload

logger = logging.getLogger(__name__)

_UNCLAIMED_COLOR = (1.0, 1.0, 1.0)


def _pyplot():
    """matplotlib is only needed while exporting, so it is imported on first use instead of at startup."""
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
        self._map = galaxy_payload.build_payload(game_id)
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

    def draw_frame(
        self,
        day: int,
        x_range: Optional[Tuple[float, float]],
        y_range: Optional[Tuple[float, float]],
    ) -> Image:
        plt = _pyplot()
        fig = plt.figure(figsize=(self.width, self.height), facecolor="k")
        ax = fig.add_subplot(111)
        ax.set_axis_off()
        self._draw_galaxy(ax, day)
        if x_range:
            ax.set_xlim(*x_range)
        if y_range:
            ax.set_ylim(*y_range)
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

    def _draw_galaxy(self, ax, day: int):
        """The map at a date, like assets/galaxy_map.js draws it from the same payload."""
        import matplotlib.patheffects as path_effects
        from matplotlib.collections import LineCollection, PolyCollection

        galaxy = self._map
        systems = _pairs(galaxy["xy"])
        vertices = _pairs(galaxy["verts"])
        owners = galaxy_payload.owners_at(galaxy, day)
        colors = {
            key: (r / 255, g / 255, b / 255) for key, (_name, (r, g, b), _id) in galaxy["countries"].items()
        }
        system_colors = [colors.get(owner, _UNCLAIMED_COLOR) for owner in owners]

        territories = [
            (polygon, owner) for polygon, owner in zip(galaxy["terr"], owners) if owner is not None and len(polygon) >= 3
        ]
        ax.add_collection(
            PolyCollection(
                [[vertices[v] for v in polygon] for polygon, _owner in territories],
                facecolors=[colors[owner] for _polygon, owner in territories],
                alpha=0.2,
                linewidths=0,
            )
        )
        lanes = _pairs(galaxy["lanes"])
        ax.add_collection(
            LineCollection(
                [(systems[a], systems[b]) for a, b in lanes],
                colors=[system_colors[a] if owners[a] == owners[b] else _UNCLAIMED_COLOR for a, b in lanes],
                linewidths=0.5,
            )
        )
        ax.add_collection(
            LineCollection(
                [(vertices[a], vertices[b]) for a, b in galaxy_payload.border_ridges(galaxy, owners)],
                colors="w",
                linewidths=0.75,
            )
        )
        if systems:
            ax.scatter(*zip(*systems), c=system_colors, s=10, zorder=2)

        positions = defaultdict(list)
        for owner, position in zip(owners, systems):
            if owner is not None:
                positions[owner].append(position)
        for owner, points in positions.items():
            ax.text(
                sum(x for x, _y in points) / len(points),
                sum(y for _x, y in points) / len(points),
                galaxy["countries"][owner][0],
                color="white",
                size="medium",
                ha="center",
                path_effects=[path_effects.withStroke(linewidth=2, foreground="black")],
            )


def _pairs(flat: list) -> list:
    return list(zip(flat[::2], flat[1::2]))
