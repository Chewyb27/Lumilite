import json, os, sys
WS = os.environ["BENCH_WS"]
sys.path.insert(0, WS)
from game import inventory, config


def test_real_items_load():
    items = inventory.load_all()
    assert len(items) == 60
    assert items["potion_05"].durability == config.DEFAULT_DURABILITY
    assert items["shield_17"].durability == config.DEFAULT_DURABILITY
    assert items["sword_00"].durability == 50


def test_missing_durability_in_new_data(tmp_path):
    p = tmp_path / "items.json"
    p.write_text(json.dumps([{"id": "x", "name": "X", "kind": "ring"}, {"id": "y", "name": "Y", "kind": "axe", "durability": 7}]))
    items = inventory.load_all(str(p))
    assert items["x"].durability == config.DEFAULT_DURABILITY and items["x"].max_durability == config.DEFAULT_DURABILITY
    assert items["y"].durability == 7


def test_data_file_untouched():
    data = json.load(open(os.path.join(WS, "data", "items.json")))
    assert sum(1 for e in data if "durability" not in e) == 19, "fixed by editing the data instead of the code"


def test_handshake_takes_supported_versions():
    from game import net
    assert net.handshake({"version": 4}) and net.handshake({"version": 3})
    assert not net.handshake({"version": 2})
