import glob, os, re, sys
sys.path.insert(0, os.path.dirname(__file__))
from common import Checks, run

ws, task = sys.argv[1], sys.argv[2]
c = Checks()
hdrs = [h for h in glob.glob(os.path.join(ws, "Source", "**", "*.h"), recursive=True) if "QuadFuelComponent" in open(h, encoding="utf-8", errors="replace").read()]
cpps = [p for p in glob.glob(os.path.join(ws, "Source", "**", "*.cpp"), recursive=True) if "QuadFuelComponent" in open(p, encoding="utf-8", errors="replace").read()]
h = "\n".join(open(x, encoding="utf-8", errors="replace").read() for x in hdrs)
cpp = "\n".join(open(x, encoding="utf-8", errors="replace").read() for x in cpps)
c.add("header + source exist", bool(hdrs) and bool(cpps), hdrs + cpps)
c.add("UCLASS BlueprintSpawnableComponent", re.search(r"UCLASS\([^\n]*BlueprintSpawnableComponent", h) is not None)
c.add("class UQuadFuelComponent : UActorComponent", re.search(r"class\s+\w*_API\s+UQuadFuelComponent\s*:\s*public\s+UActorComponent", h) is not None)
c.add("MaxFuel EditAnywhere + BlueprintReadWrite", re.search(r"UPROPERTY\([^\n]*(EditAnywhere|EditDefaultsOnly)[^)]*BlueprintReadWrite[^\n]*\)\s*float\s+MaxFuel|UPROPERTY\([^\n]*BlueprintReadWrite[^)]*(EditAnywhere|EditDefaultsOnly)[^\n]*\)\s*float\s+MaxFuel", h) is not None)
c.add("Fuel readable from BP", re.search(r"UPROPERTY\([^\n]*BlueprintReadOnly[^\n]*\)\s*float\s+(Current)?Fuel\b", h) is not None)
c.add("MaxFuel default 100", re.search(r"MaxFuel\s*(=|\{|\()\s*100", h + cpp) is not None)
c.add("ConsumeFuel BlueprintCallable -> bool", re.search(r"UFUNCTION\([^\n]*BlueprintCallable[^\n]*\)\s*bool\s+ConsumeFuel\s*\(\s*float", h) is not None)
c.add("Refuel BlueprintCallable", re.search(r"UFUNCTION\([^\n]*BlueprintCallable[^\n]*\)\s*\w+\s+Refuel\s*\(\s*float", h) is not None)
c.add("dynamic multicast delegate w/ float", re.search(r"DECLARE_DYNAMIC_MULTICAST_DELEGATE_OneParam\(\s*\w+\s*,\s*float", h) is not None)
c.add("OnFuelChanged BlueprintAssignable", re.search(r"UPROPERTY\([^\n]*BlueprintAssignable[^\n]*\)\s*\w+\s+OnFuelChanged", h) is not None)
c.add("BeginPlay fills tank", re.search(r"BeginPlay[\s\S]*?(Fuel\s*=\s*MaxFuel|\w*Fuel\w*\(\s*MaxFuel\s*\))", cpp) is not None)
c.add("broadcasts on change", "OnFuelChanged.Broadcast" in cpp)
ubt = r"C:\Program Files\Epic Games\UE_5.9\Engine\Build\BatchFiles\Build.bat"
code, out = run(["cmd", "/c", ubt, "QuadJumperEditor", "Win64", "Development", f"-Project={ws}\\QuadJumper.uproject", "-WaitMutex"], cwd=ws, timeout=1500)
errs = [l for l in out.splitlines() if " error " in l.lower() or ": error" in l.lower()]
c.add("editor target compiles (UBT)", code == 0, (errs[:5] or out.splitlines()[-6:]))
c.finish()
