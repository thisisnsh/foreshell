import copy

from foreshell import config


def test_nested_settings_are_saved_and_defaults_stay_put():
    before = copy.deepcopy(config.DEFAULTS)
    cfg = config.load()
    config.set_path(cfg, "llm.enabled", False)
    config.save(cfg)
    assert config.load()["llm"]["enabled"] is False
    assert config.DEFAULTS == before
