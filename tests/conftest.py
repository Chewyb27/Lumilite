import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(Path(__file__).parent))
os.environ["LUMINITE_FAKE_KEYRING"] = "1"


@pytest.fixture(autouse=True)
def home(tmp_path, monkeypatch):
    """Every test gets its own empty data folder and an empty in-memory keyring."""
    monkeypatch.setenv("LUMINITE_HOME", str(tmp_path / "home"))
    from luminite import events, keystore, mindviz
    keystore._memory_store = {}
    events.reset()
    mindviz._map_cache.clear()
    yield tmp_path / "home"


@pytest.fixture
def repo(tmp_path):
    if not shutil.which("git"):
        pytest.skip("git not installed")
    r = tmp_path / "repo"
    r.mkdir()
    for args in (["init", "-q"], ["config", "user.email", "t@example.com"], ["config", "user.name", "Tester"],
                 ["config", "commit.gpgsign", "false"]):
        subprocess.run(["git", *args], cwd=r, check=True)
    (r / "README.md").write_text("# demo\n", encoding="utf-8")
    subprocess.run(["git", "add", "-A"], cwd=r, check=True)
    subprocess.run(["git", "commit", "-qm", "init"], cwd=r, check=True)
    return r


@pytest.fixture
def fake_llm():
    import fake_llm as fl
    fl.calls.clear()
    srv = fl.serve(0)
    yield f"http://127.0.0.1:{srv.server_address[1]}/v1", fl.calls
    srv.shutdown()
