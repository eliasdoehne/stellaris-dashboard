import atexit
import os
import pathlib
import shutil
import tempfile

import pytest

# Keep the tests away from the settings and output folder of the working directory:
# the settings are read from (and only ever written to) a temporary folder.
_TEST_DIR = pathlib.Path(tempfile.mkdtemp(prefix="stellaris-dashboard-test-"))
atexit.register(shutil.rmtree, _TEST_DIR, ignore_errors=True)
os.environ["STELLARIS_DASHBOARD_CONFIG"] = str(_TEST_DIR / "config.yml")

from stellarisdashboard import config as dashboard_config  # noqa: E402

# the language and the mods of the installed game must not change the results
dashboard_config.DEFAULT_SETTINGS["stellaris_user_data_path"] = _TEST_DIR / "user_data"
dashboard_config.CONFIG.stellaris_user_data_path = _TEST_DIR / "user_data"


@pytest.fixture(scope="session", autouse=True)
def initialize_config():
    dashboard_config.initialize()
    dashboard_config.CONFIG.base_output_path = _TEST_DIR / "output"


@pytest.fixture(autouse=True)
def no_prewarm(monkeypatch):
    """Simulated imports must not start a background thread that reads other tests' databases."""
    from stellarisdashboard import serving_cache

    monkeypatch.setattr(serving_cache.PREWARMER, "hooks", [])


def pytest_configure(config):
    config.addinivalue_line(
        "markers", "skip_github_actions: mark tests to only run locally"
    )
