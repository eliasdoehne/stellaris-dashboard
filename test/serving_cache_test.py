import threading
import time

import pytest

from stellarisdashboard import config, serving_cache


@pytest.fixture
def cache(monkeypatch):
    monkeypatch.setattr(serving_cache, "_caches", [])
    return serving_cache.GameCache(10, size_of=len)


def test_the_least_recently_used_entries_are_dropped(cache):
    cache.put(("a", 1), "12345")
    cache.put(("a", 2), "12345")
    assert cache.get(("a", 1)) == "12345"
    cache.put(("b", 1), "12345")
    assert cache.keys() == [("a", 1), ("b", 1)] and cache.size == 10
    cache.put(("b", 1), "123")  # replaces the entry
    assert cache.size == 8
    cache.put(("b", 2), "larger than the cache")  # still kept, for the next request
    assert cache.keys() == [("b", 2)]
    assert cache.get(("a", 1)) is None and cache.get(("a", 1), "default") == "default"


def test_an_import_clears_only_its_game(cache):
    cache.put(("a", 1), "1")
    cache.put(("b", 1), "1")
    serving_cache.game_imported("a")
    assert cache.keys() == [("b", 1)] and cache.size == 1
    serving_cache.clear_all()
    assert len(cache) == 0 and cache.size == 0


def test_simultaneous_requests_build_once(cache):
    builds, results = [], []

    def build():
        builds.append(1)
        time.sleep(0.1)
        return "page"

    threads = [
        threading.Thread(target=lambda: results.append(cache.get_or_build(("a", 1), build))) for _ in range(4)
    ]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert results == ["page"] * 4 and builds == [1]


def test_every_setting_is_part_of_the_signature(monkeypatch):
    signature = serving_cache.settings_signature()
    assert serving_cache.settings_signature() == signature
    for key in ("show_everything", "stellaris_language", "dashboard_language", "plot_height"):
        with monkeypatch.context() as m:
            m.setattr(config.CONFIG, key, "other")
            assert serving_cache.settings_signature() != signature, key


def test_the_prewarm_waits_for_the_last_of_a_series_of_imports():
    prewarmer = serving_cache.Prewarmer(quiet_seconds=0.2)
    prepared = []
    prewarmer.request("ignored")  # nothing to prepare
    prewarmer.hooks += [lambda game_id: 1 / 0, prepared.append]  # a failing hook does not stop the others
    for _ in range(5):
        prewarmer.request("a")
        prewarmer.request("b")
        time.sleep(0.02)
    assert prepared == []
    deadline = time.monotonic() + 10
    while len(prepared) < 2 and time.monotonic() < deadline:
        time.sleep(0.01)
    assert sorted(prepared) == ["a", "b"]
    while prewarmer._running and time.monotonic() < deadline:
        time.sleep(0.01)
    prewarmer.request("a")  # starts again after a pause
    while len(prepared) < 3 and time.monotonic() < deadline:
        time.sleep(0.01)
    assert prepared[2:] == ["a"]


def test_only_the_latest_views_count(monkeypatch):
    now = [1000.0]
    monkeypatch.setattr(serving_cache.time, "monotonic", lambda: now[0])
    views = serving_cache.RecentViews(seconds=60, max_pages=2)
    assert views.get("a") == []
    for page in ("1", "2", "3", "2"):
        views.add("a", page)
        now[0] += 1
    assert views.get("a") == ["2", "3"] and views.get("b") == []
    now[0] += 58.5
    assert views.get("a") == ["2"]
    now[0] += 60
    assert views.get("a") == []


def test_the_lasting_part_of_the_state():
    state = serving_cache.GameState((1, 2), 5, None, False, "settings")
    assert state.lasting == state._replace(database=(2, 3), import_number=6).lasting
    for change in (dict(replacement_number=6), dict(show_everything=True), dict(settings="others")):
        assert state.lasting != state._replace(**change).lasting
