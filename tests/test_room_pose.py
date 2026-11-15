"""The room's relaxed pose rests the arms against the body for any build (static/room.js + static/body_collision.js).
The check itself is JavaScript, on synthetic skeletons: tests/room_pose_test.mjs."""

import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]


def test_relaxed_arms_rest_against_the_body_for_any_build():
    node = shutil.which("node")
    if not node:
        pytest.skip("node is not installed")
    out = subprocess.run([node, str(ROOT / "tests" / "room_pose_test.mjs")], capture_output=True, text=True, timeout=120)
    assert out.returncode == 0, out.stdout[-2000:] + out.stderr[-2000:]


def test_room_uses_the_same_pose_numbers_as_the_check():
    room = (ROOT / "static" / "room.js").read_text(encoding="utf-8")
    check = (ROOT / "tests" / "room_pose_test.mjs").read_text(encoding="utf-8")
    line = "const ARM_DOWN = 1.43, ELBOW_BEND = 0.22;"
    assert line in room and line in check
