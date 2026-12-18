"""Screenshots of a bench task while the agent works on it, for watching progress.

    python snapper.py --engine godot --ws <out>/ws/godot_mech --out <out>/snaps/godot_mech
    python snapper.py --engine unreal --ws <out>/ws/unreal_mech --out <out>/snaps/unreal_mech

Every --every seconds, if any file in the workspace changed since the last picture (Godot) or always (Unreal, whose
editor changes without files changing), it takes one and prints "SNAP <path>". Godot: plays main.tscn for a moment
in a small window (snap_godot.gd). Unreal: a picture of the editor window. Stops when the workspace's
.bench_done file appears or after --max seconds.
"""
import argparse
import hashlib
import os
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
GODOT = r"C:\Godot\Godot_v4.8-stable_win64_console.exe"
SKIP = {".git", ".godot", "Intermediate", "Saved", "DerivedDataCache", "Binaries", ".vs", "Library", "Temp", "Logs", "UserSettings", "obj"}

PS_WINDOW = r"""
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public class W {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  public struct RECT { public int L, T, R, B; }
}
'@
$p = Get-Process UnrealEditor -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if (-not $p) { exit 2 }
$r = New-Object W+RECT; [W]::GetWindowRect($p.MainWindowHandle, [ref]$r) | Out-Null
$w = $r.R - $r.L; $h = $r.B - $r.T
if ($w -lt 50) { exit 3 }
$bmp = New-Object System.Drawing.Bitmap $w, $h
$g = [System.Drawing.Graphics]::FromImage($bmp); $dc = $g.GetHdc()
[W]::PrintWindow($p.MainWindowHandle, $dc, 2) | Out-Null
$g.ReleaseHdc($dc); $g.Dispose()
$s = [Math]::Min(1.0, 1280.0 / $w)
$out = New-Object System.Drawing.Bitmap ([int]($w * $s)), ([int]($h * $s))
$g2 = [System.Drawing.Graphics]::FromImage($out); $g2.DrawImage($bmp, 0, 0, $out.Width, $out.Height); $g2.Dispose()
$out.Save($args[0], [System.Drawing.Imaging.ImageFormat]::Png)
"""


def newest(ws: Path) -> float:
    t = 0.0
    for root, dirs, files in os.walk(ws):
        dirs[:] = [d for d in dirs if d not in SKIP]
        for f in files:
            try:
                t = max(t, os.path.getmtime(os.path.join(root, f)))
            except OSError:
                pass
    return t


def snap_godot(ws: Path, png: Path) -> bool:
    if not (ws / "main.tscn").is_file():
        return False
    subprocess.run([GODOT, "--path", str(ws), "--resolution", "960x540", "--position", "40,40", "--script",
                    str(HERE / "snap_godot.gd"), "--", str(png)], capture_output=True, timeout=120)
    return png.is_file()


def snap_unreal(png: Path) -> bool:
    script = png.with_suffix(".ps1")
    script.write_text(PS_WINDOW, encoding="utf-8")
    subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(script), str(png)],
                   capture_output=True, timeout=60)
    script.unlink(missing_ok=True)
    return png.is_file()


UNITY = r"D:\Unity\Editors\6000.3.30f1\Editor\Unity.exe"


def snap_unity(ws: Path, png: Path) -> bool:
    """Unity locks an open project, so the picture is taken in a mirror of it (with its own Library and the
    BenchSnap editor script), never in the workspace the agent is using."""
    if not (ws / "Assets" / "Scenes" / "Main.unity").is_file():
        return False
    mirror = png.parent.parent / (png.parent.name + "_project")
    for d in ["Assets", "Packages", "ProjectSettings"]:
        # /XD keeps the snap tool (only in the mirror) from being purged
        subprocess.run(["robocopy", str(ws / d), str(mirror / d), "/MIR", "/XD", "BenchSnapTool", "BenchGrader", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"],
                       capture_output=True)
    tool = mirror / "Assets" / "BenchSnapTool" / "Editor"
    if not (tool / "BenchSnap.cs").is_file():
        tool.mkdir(parents=True, exist_ok=True)
        (tool / "BenchSnap.cs").write_text((HERE / "snap_unity" / "BenchSnap.cs").read_text(encoding="utf-8"), encoding="utf-8")
    subprocess.run([UNITY, "-batchmode", "-quit", "-projectPath", str(mirror), "-executeMethod", "BenchSnap.Shot",
                    "-snapOut", str(png), "-logFile", str(mirror.parent / "snap_unity.log")], capture_output=True, timeout=600)
    return png.is_file()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--engine", choices=["godot", "unity", "unreal"], required=True)
    ap.add_argument("--ws", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--every", type=float, default=60)
    ap.add_argument("--max", type=float, default=3600)
    a = ap.parse_args()
    ws, out = Path(a.ws), Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    seen_t, last_hash, n, t0 = 0.0, None, 0, time.time()
    while time.time() - t0 < a.max:
        if (ws / ".bench_done").exists():
            break
        if ws.is_dir():
            t = newest(ws)
            if a.engine == "unreal" or t > seen_t:
                seen_t = t
                png = out / f"{n:03d}_{time.strftime('%H%M%S')}.png"
                try:
                    ok = {"godot": lambda: snap_godot(ws, png), "unity": lambda: snap_unity(ws, png), "unreal": lambda: snap_unreal(png)}[a.engine]()
                except subprocess.TimeoutExpired:
                    ok = False
                if ok:
                    h = hashlib.md5(png.read_bytes()).hexdigest()
                    if h == last_hash:
                        png.unlink()
                    else:
                        last_hash, n = h, n + 1
                        print(f"SNAP {png}", flush=True)
        time.sleep(a.every)
    print("SNAPPER DONE", flush=True)


if __name__ == "__main__":
    main()
