import re

import pytest

from stellarisdashboard.dashboard_app import flask_app, static_assets


@pytest.fixture
def client():
    return flask_app.test_client()


def asset_path(name):
    with flask_app.test_request_context("/"):
        return static_assets.asset_url(name)


def test_asset_url_contains_the_content_hash():
    url = asset_path("app.js")
    assert re.fullmatch(r"/assets/v/[0-9a-f]{12}/app\.js", url)
    assert url == asset_path("app.js")
    assert asset_path("app.css") != url
    assert asset_path("vendor/uPlot.iife.min.js").endswith("/vendor/uPlot.iife.min.js")


def test_unknown_asset_falls_back_to_unversioned_url():
    assert asset_path("does-not-exist.js") == "/assets/does-not-exist.js"


def test_versioned_asset_is_immutable(client):
    response = client.get(asset_path("galaxy_map.js"))
    assert response.status_code == 200
    assert response.headers["Cache-Control"] == "public, max-age=31536000, immutable"
    assert response.mimetype in ("text/javascript", "application/javascript")
    assert "Content-Encoding" not in response.headers


def test_versioned_bundle_is_immutable_and_conditional(client):
    url = asset_path("app.css")
    response = client.get(url)
    assert response.status_code == 200
    assert response.headers["Cache-Control"] == "public, max-age=31536000, immutable"
    assert response.mimetype == "text/css"
    again = client.get(url, headers={"If-None-Match": response.headers["ETag"]})
    assert again.status_code == 304


def test_wrong_hash_is_not_served(client):
    assert client.get("/assets/v/000000000000/app.js").status_code == 404
    assert client.get("/assets/v/000000000000/galaxy_map.js").status_code == 404


def test_unversioned_paths_revalidate(client):
    for path in ("/assets/galaxy_map.js", "/assets/app.js", "/assets/app.css"):
        response = client.get(path)
        assert response.status_code == 200
        assert "no-cache" in response.headers["Cache-Control"]
        assert "immutable" not in response.headers["Cache-Control"]
        again = client.get(path, headers={"If-None-Match": response.headers["ETag"]})
        assert again.status_code == 304


def test_bundles_concatenate_sources_in_order(client):
    assets = static_assets._asset_dir()
    for name, parts in static_assets.BUNDLES.items():
        body = client.get(asset_path(name)).data
        position = 0
        for part in parts:
            source = (assets / part).read_bytes().rstrip(b"\n")
            found = body.find(source, position)
            assert found >= position, f"{part} missing or out of order in {name}"
            position = found + len(source)


def test_hash_follows_content(tmp_path, monkeypatch):
    (tmp_path / "theme.css").write_text("a{}")
    (tmp_path / "other.js").write_text("1")
    monkeypatch.setattr(static_assets, "BUNDLES", {"app.css": ["theme.css"]})
    monkeypatch.setattr(flask_app, "static_folder", str(tmp_path))
    static_assets.build()
    first = static_assets._hashes["app.css"]
    (tmp_path / "theme.css").write_text("a{color:red}")
    static_assets.build()
    assert static_assets._hashes["app.css"] != first
    assert "other.js" in static_assets._hashes
    monkeypatch.undo()
    static_assets.build()


def test_pages_link_the_bundles_only(client):
    html = client.get("/import/").get_data(as_text=True)
    assert asset_path("app.js") in html
    assert asset_path("app.css") in html
    assert html.count("<script src=") == 1
    assert html.count('rel="stylesheet"') == 1
    assert 'name="htmx-config"' in html
