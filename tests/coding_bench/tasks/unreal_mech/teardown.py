"""Closes the Unreal editor the unreal_mech task opened (asks it to exit, then makes sure), and only that one.

    python teardown.py <ws>
"""
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from unreal_mcp import Editor  # noqa: E402

ws = Path(sys.argv[1])
pid_file = ws.parent / f"{ws.name}.editor_pid"
pid = pid_file.read_text().strip() if pid_file.is_file() else ""
try:
    Editor().call("EditorToolset.EditorAppToolset", "ExitEditor", {}, timeout=30)
    time.sleep(15)
except Exception:
    pass
if pid:
    # the agent may have restarted the editor (rebuild_editor): then this pid is gone and the new one is found by
    # its command line naming this workspace's project
    subprocess.run(["taskkill", "/F", "/PID", pid], capture_output=True)
ps = ("Get-CimInstance Win32_Process -Filter \"Name='UnrealEditor.exe'\" | Where-Object { $_.CommandLine -like '*"
      + str(ws).replace("'", "''") + "*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }")
subprocess.run(["powershell", "-NoProfile", "-Command", ps], capture_output=True)
pid_file.unlink(missing_ok=True)
