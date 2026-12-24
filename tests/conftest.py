import pytest


@pytest.fixture(autouse=True)
def home(tmp_path, monkeypatch):
    """No test may touch the real ~/.foreshell."""
    from foreshell import config

    for name in ("DB", "SOCK", "PIDFILE", "LOG", "WEIGHTS", "CONFIG", "LINKS", "SHELL_DIR"):
        monkeypatch.setattr(config, name, tmp_path / getattr(config, name).name)
    monkeypatch.setattr(config, "HOME", tmp_path)
    return tmp_path
