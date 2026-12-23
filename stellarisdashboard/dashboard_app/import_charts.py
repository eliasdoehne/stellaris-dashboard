"""The charts of the Activity page about the imported saves: the timings of the last ones, how the import
times of all of them are distributed, and size and import time over the in-game date.

Everything is computed here in percent of the plot. The template (_activity_imports.html) draws the
lines as an SVG that is stretched to the plot, and puts bars and texts on it. activity.js only moves
the cursor to a save and shows its values.
"""

import json
import math
import statistics
from typing import Any, Callable, Dict, Iterable, List, Optional, Tuple

from stellarisdashboard import activity, datamodel
from stellarisdashboard.i18n import gettext as _

MAX_COLORED_GAMES = 3  # the colors that can be told apart in crossing lines; other games are gray
MAX_POINTS_WITH_DOTS = 40  # per game: with more, the dots would hide the line
MAX_POINTS_IN_LINE = 120  # per game: with more, the line shows medians and a band the range around them
NUM_MEDIANS = 60
NUM_RECENT = 20
MIN_BINS, MAX_BINS = 8, 24

_X_STEPS = [1, 2, 3, 6] + [12 * years for years in (1, 2, 5, 10, 20, 25, 50, 100, 200, 500, 1000)]  # months
_MAX_X_TICKS = 5
_X_MARGIN = 0.04
_MAX_Y_STEPS = 4


def latest_per_date(records: Iterable[activity.ImportRecord]) -> List[activity.ImportRecord]:
    """The imported saves in the order of their game date. If a date was imported again, the last import counts."""
    by_date = {
        (r.game_id, r.game_date): r for r in records if r.outcome == activity.OUTCOME_IMPORTED and r.game_date
    }
    return sorted(by_date.values(), key=lambda r: datamodel.date_to_days(r.game_date))


def x_axis(first: int, last: int) -> Tuple[int, int, List[Tuple[int, str]]]:
    """
    The first and last day of the axis, and (day, text) of its round dates, or of both ends if there are
    fewer than two. The axis is a little longer than the data if it then ends at a round date.
    """
    months = (last - first) / 30
    step = next((s for s in _X_STEPS if months / s <= _MAX_X_TICKS - 1), _X_STEPS[-1])
    margin = _X_MARGIN * (last - first)
    ticks = []
    for month in range(math.ceil((first - margin) / 30 / step) * step, math.floor((last + margin) / 30) + 1, step):
        date = datamodel.days_to_date(30 * month)
        ticks.append((30 * month, date.split(".")[0] if step >= 12 else date.rsplit(".", 1)[0]))
    if len(ticks) < 2:
        ticks = [(day, datamodel.days_to_date(day)) for day in sorted({first, last})]
    return min(first, ticks[0][0]), max(last, ticks[-1][0]), ticks


def _round_step(least: float) -> float:
    """The smallest of 1, 2, 2.5, 5, 10, 20, 25, ... (or 0.1, 0.2, ...) that is not below `least`."""
    magnitude = 10 ** math.floor(math.log10(least))
    return next(m * magnitude for m in (1, 2, 2.5, 5, 10) if least <= m * magnitude * (1 + 1e-9))


def y_ticks(highest: float, whole: bool = False) -> List[float]:
    """Round values from 0 up to the first one that is not below `highest`; only whole numbers for counts."""
    if highest <= 0:
        return [0, 1]
    step = _round_step(highest / _MAX_Y_STEPS)
    if whole:
        step = math.ceil(step)
    return [i * step for i in range(math.ceil(highest / step - 1e-9) + 1)]


def _axis_unit(highest: float, units: List[Tuple[float, str]]) -> Tuple[float, str]:
    """The largest of the units (size, name) that is not larger than the highest value, or the smallest."""
    return next((u for u in units if highest >= u[0]), units[-1])


_SECONDS = [(1.0, "s"), (0.001, "ms")]
BYTES = [(1024.0**3, "GB"), (1024.0**2, "MB"), (1024.0, "KB")]


def _line(points: List[Tuple[float, float]]) -> str:
    return "M" + "L".join(f"{x:.2f} {y:.2f}" for x, y in points)


def _medians(points: List[Tuple[float, float]]) -> Tuple[List[Tuple[float, float]], List[Tuple[float, float]]]:
    """The medians of sections of a long line, and the outline of the range that 80 % of their values are in."""
    first, last = points[0][0], points[-1][0]
    width = (last - first) / NUM_MEDIANS or 1
    sections: Dict[int, List[Tuple[float, float]]] = {}
    for x, value in points:
        sections.setdefault(min(int((x - first) / width), NUM_MEDIANS - 1), []).append((x, value))
    line, low, high = [], [], []
    for section in sections.values():  # in the order of x, like the points
        values = sorted(value for _x, value in section)
        x = statistics.fmean(x for x, _value in section)
        tenth = len(values) // 10
        line.append((x, statistics.median(values)))
        low.append((x, values[tenth]))
        high.append((x, values[-1 - tenth]))
    return line, low + high[::-1]


def y_axis(highest: float, units: List[Tuple[float, str]]) -> Tuple[float, List[Tuple[float, str]]]:
    """The value at the top of a plot, and (y, text) of its ticks."""
    unit, unit_name = _axis_unit(highest, units)
    ticks = y_ticks(highest / unit)
    return ticks[-1] * unit, [(100 * (1 - t / ticks[-1]), f"{t:g} {unit_name}" if t else "0") for t in ticks]


class Histogram:
    """How often which import times (in seconds) occurred."""

    def __init__(self, values: List[float]):
        ordered = sorted(values)
        lowest, highest = ordered[0], ordered[-1]
        # a few very slow imports must not squeeze all others into one bar: they share the last one
        common = ordered[int(0.99 * (len(ordered) - 1))]
        self.has_outliers = len(ordered) >= 100 and highest > 1.5 * common
        if self.has_outliers:
            highest = common
        self.unit, self.unit_name = _axis_unit(highest, _SECONDS)
        lowest, highest = lowest / self.unit, highest / self.unit
        num_bins = min(MAX_BINS, 4 + math.isqrt(len(ordered)))
        self.step = _round_step((highest - lowest) / num_bins or max(highest, 1.0) / 10)
        self.start = math.floor(lowest / self.step)  # in steps, like all positions
        self.num_bins = math.floor(highest / self.step) - self.start + 1 + self.has_outliers
        if self.num_bins < MIN_BINS:  # empty bars on both sides
            self.start = max(0, self.start - (MIN_BINS - self.num_bins) // 2)
            self.num_bins = MIN_BINS
        self.counts = [0] * self.num_bins
        for value in values:
            self.counts[self.bin_of(value)] += 1
        self.median = statistics.median(ordered)

    def position(self, seconds: float) -> float:
        return min(max(seconds / self.unit / self.step - self.start, 0), self.num_bins)

    def bin_of(self, seconds: float) -> int:
        return min(int(self.position(seconds)), self.num_bins - 1)

    def _edge(self, index: int) -> str:
        return f"{(self.start + index) * self.step:g}"

    def bin_text(self, index: int) -> str:
        if self.has_outliers and index == self.num_bins - 1:
            return f"> {self._edge(index)} {self.unit_name}"
        return f"{self._edge(index)}–{self._edge(index + 1)} {self.unit_name}"

    def as_chart(self) -> Dict[str, Any]:
        ticks = y_ticks(max(self.counts), whole=True)
        # the sixth of the edges at most, and none at the open end of the last bin
        every = math.ceil(self.num_bins / 6)
        edges = range(0, self.num_bins + (not self.has_outliers), every)
        return dict(
            total=sum(self.counts),
            bins=[dict(count=n, height=100 * n / ticks[-1], text=self.bin_text(i)) for i, n in enumerate(self.counts)],
            y_ticks=[(100 * (1 - t / ticks[-1]), f"{t:,}") for t in ticks],
            x_ticks=[(100 * i / self.num_bins, f"{self._edge(i)} {self.unit_name}") for i in edges],
            median_x=100 * self.position(self.median) / self.num_bins,
        )


def _recent_chart(saves: List[activity.ImportRecord]) -> Dict[str, Any]:
    """The last imports as stacked bars, in the order in which they were imported."""
    recent = sorted(enumerate(saves), key=lambda s: s[1].seq)[-NUM_RECENT:]
    top, ticks = y_axis(max(r.total_seconds for _i, r in recent), _SECONDS)
    last = len(recent) - 1
    return dict(
        bars=[
            dict(save=index, parse_height=100 * r.parse_seconds / top, update_height=100 * r.import_seconds / top)
            for index, r in recent
        ],
        y_ticks=ticks,
        x_ticks=[
            (100 * (i + 0.5) / NUM_RECENT, r.game_date.rsplit(".", 1)[0]) for i, (_index, r) in enumerate(recent) if (last - i) % 5 == 0
        ],
    )


def import_charts(
    records: Iterable[activity.ImportRecord],
    game_order: List[str],
    game_names: Dict[str, str],
    format_duration: Callable[[Optional[float]], str],
    format_bytes: Callable[[Optional[int]], str],
) -> Optional[Dict[str, Any]]:
    """
    The charts of the imported saves; None if there are none.

    :param game_order: The games in a fixed order, so that a game keeps its color.
    """
    records = list(records)
    saves = latest_per_date(records)
    if not saves:
        return None
    days = [datamodel.date_to_days(r.game_date) for r in saves]
    first, last, x_ticks = x_axis(days[0], days[-1])

    def x_of(day: int) -> float:
        return 100 * (day - first) / (last - first) if last > first else 50.0

    shown = {r.game_id for r in saves}
    games = [g for g in game_order if g in shown]
    game_index = {game_id: i for i, game_id in enumerate(games)}
    metrics = [
        (_("Save file size"), BYTES, format_bytes, lambda r: r.save_size),
        (_("Import time"), _SECONDS, format_duration, lambda r: r.total_seconds),
        (_("Database size"), BYTES, format_bytes, lambda r: r.db_size),
    ]
    latest = saves.index(max(saves, key=lambda r: r.seq))
    histogram = Histogram([r.total_seconds for r in records if r.outcome == activity.OUTCOME_IMPORTED])
    # per save: [x, game, date, file name, [[y, text] per chart over the date], [parsing, update], bin of the histogram]
    points: List[List[Any]] = [
        [
            round(x_of(day), 2),
            game_index[r.game_id],
            r.game_date,
            r.save_name,
            [],
            [format_duration(r.parse_seconds), format_duration(r.import_seconds)],
            histogram.bin_of(r.total_seconds),
        ]
        for day, r in zip(days, saves)
    ]
    charts = []
    for label, units, format_value, value_of in metrics:
        values = [value_of(r) for r in saves]
        lines: List[List[Tuple[float, float]]] = [[] for _game in games]
        for point, value in zip(points, values):
            if value is not None:
                lines[point[1]].append((point[0], value))
        bands: List[Optional[List[Tuple[float, float]]]] = [None for _game in games]
        for index, line in enumerate(lines):
            if len(line) > MAX_POINTS_IN_LINE:
                lines[index], bands[index] = _medians(line)
        top, ticks = y_axis(max((v for line in [*lines, *filter(None, bands)] for _x, v in line), default=0), units)

        def y_of(value: float) -> float:
            return max(0, 100 * (1 - value / top))  # rare values may be higher than the medians and their range

        for point, value in zip(points, values):
            point[4].append([None if value is None else round(y_of(value), 2), format_value(value)])
        series = []
        for index, (line, band) in enumerate(zip(lines, bands)):
            if line:
                line = [(x, y_of(value)) for x, value in line]
                path = _line(line)
                series.append(dict(
                    color=min(index, MAX_COLORED_GAMES),
                    line=path,
                    area=f"{path}L{line[-1][0]:.2f} 100L{line[0][0]:.2f} 100Z" if len(games) == 1 and len(line) > 1 else None,
                    # a line of no length with round ends is a dot that the stretched SVG does not distort
                    dots="".join(f"M{x:.2f} {y:.2f}h0" for x, y in line) if len(line) <= MAX_POINTS_WITH_DOTS else None,
                    band=f"{_line([(x, y_of(value)) for x, value in band])}Z" if band and len(games) == 1 else None,
                ))
        charts.append(dict(
            label=label,
            value=format_value(values[latest]),
            series=series[::-1],  # the first games are drawn on top of the others
            y_ticks=ticks,
        ))
    return dict(
        recent=_recent_chart(saves),
        histogram=histogram.as_chart(),
        median=format_duration(histogram.median),
        charts=charts,
        x_ticks=[(x_of(day), text) for day, text in x_ticks],
        games=[
            dict(game_id=g, name=game_names.get(g, g), color=min(i, MAX_COLORED_GAMES))
            for i, g in enumerate(games)
        ],
        latest=latest,
        points=json.dumps(points, separators=(",", ":")),
        latest_save=saves[latest],
    )
