// Lumilite's bridge (written by Lumilite; safe to delete -- it puts it back when it needs it).
// Lets Lumilite's unity tool work through this editor: the one you have open, or one Lumilite started in the background
// (batch mode, which closes itself when Lumilite is done with it). Commands arrive in Library/Lumilite/cmd, answers go to
// Library/Lumilite/res. In your own editor it never touches a scene with unsaved changes.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text.RegularExpressions;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEditor.SceneManagement;
using UnityEditor.TestTools.TestRunner.Api;
using UnityEngine;

namespace Lumilite
{
    [Serializable] class Cmd { public string id = ""; public string action = ""; public string method = ""; public string platform = ""; public string filter = ""; public int limit; public int stage; public double since; public bool recompiled; public string note = ""; }
    [Serializable] class Res { public string id = ""; public string action = ""; public string status = "ok"; public string error = ""; public string[] compileErrors = new string[0]; public string[] errors = new string[0]; public string[] logged = new string[0]; public string xml = ""; public string note = ""; }
    [Serializable] class Beat { public int pid; public bool batch; public bool busy; public bool playing; public bool compiling; public string version = "1"; }

    static class Util
    {
        /// Calls a static method with no arguments by its full name; null if it ran, else what went wrong.
        public static string Invoke(string full)
        {
            int dot = full.LastIndexOf('.');
            if (dot <= 0) return "method must be a full name like MyBuilder.Build";
            string typeName = full.Substring(0, dot), name = full.Substring(dot + 1);
            Type type = null;
            foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                type = asm.GetType(typeName);
                if (type != null) break;
            }
            if (type == null) return "there's no class " + typeName + " (check the namespace, and that the script compiled)";
            var m = type.GetMethod(name, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
            if (m == null) return typeName + " has no static method " + name + "() without arguments";
            try { m.Invoke(null, null); return null; }
            catch (TargetInvocationException e) { var x = e.InnerException ?? e; return x.GetType().Name + ": " + x.Message + " " + Where(x.StackTrace); }
            catch (Exception e) { return e.GetType().Name + ": " + e.Message; }
        }

        public static string Where(string stack)
        {
            foreach (var line in (stack ?? "").Split('\n'))
            {
                int k = line.IndexOf("Assets/", StringComparison.Ordinal);
                if (k < 0) k = line.IndexOf("Assets\\", StringComparison.Ordinal);
                if (k >= 0) return "(at " + line.Substring(k).Trim().TrimEnd(')').Replace('\\', '/') + ")";
            }
            return "";
        }

    }

    [InitializeOnLoad]
    static class Bridge
    {
        static readonly string Root = Path.GetFullPath(Path.Combine("Library", "Lumilite"));
        static string CmdDir => Path.Combine(Root, "cmd");
        static string ResDir => Path.Combine(Root, "res");
        static string CurrentPath => Path.Combine(Root, "current.json");
        static string CompilePath => Path.Combine(Root, "compile.txt");
        static string LogPath => Path.Combine(Root, "current.log");
        static string BeatPath => Path.Combine(Root, "bridge.json");
        static readonly object logLock = new object();
        static double lastBeat, lastParentCheck;
        static TestRunnerApi api;

        static Bridge()
        {
            Directory.CreateDirectory(CmdDir);
            Directory.CreateDirectory(ResDir);
            EditorApplication.update += Tick;
            CompilationPipeline.compilationStarted += _ => { try { File.Delete(CompilePath); } catch { } };
            CompilationPipeline.assemblyCompilationFinished += (asm, msgs) =>
            {
                var errs = msgs.Where(m => m.type == CompilerMessageType.Error).Select(m => m.message.Replace("\r", " ").Replace("\n", " ")).ToArray();
                if (errs.Length > 0) try { File.AppendAllLines(CompilePath, errs); } catch { }
            };
            Application.logMessageReceivedThreaded += OnLog;
            api = ScriptableObject.CreateInstance<TestRunnerApi>();
            api.RegisterCallbacks(new Callbacks());
            if (SessionState.GetFloat("lumilite.lastWork", -1) < 0) SessionState.SetFloat("lumilite.lastWork", (float)EditorApplication.timeSinceStartup);
        }

        static void WriteAtomic(string path, string text)
        {
            var tmp = path + ".tmp";
            File.WriteAllText(tmp, text);
            if (File.Exists(path)) File.Delete(path);
            File.Move(tmp, path);
        }

        static Cmd Load()
        {
            try { return File.Exists(CurrentPath) ? JsonUtility.FromJson<Cmd>(File.ReadAllText(CurrentPath)) : null; } catch { return null; }
        }

        static void Save(Cmd c) { WriteAtomic(CurrentPath, JsonUtility.ToJson(c)); }

        static void OnLog(string msg, string stack, LogType type)
        {
            if (msg != null && msg.StartsWith("[Lumilite]")) return;
            try
            {
                if (!File.Exists(CurrentPath)) return;
                var line = type + "\t" + (msg ?? "").Replace("\t", " ").Replace("\r", " ").Replace("\n", " ") + "\t" + Util.Where(stack);
                lock (logLock) File.AppendAllText(LogPath, line + "\n");
            }
            catch { }
        }

        /// A background Unity closes when the Lumilite that started it is gone (crashed, or stopped), so it never keeps
        /// the project locked.
        static void CheckParent(double now)
        {
            if (!Application.isBatchMode || now - lastParentCheck < 3) return;
            lastParentCheck = now;
            int pid;
            if (!int.TryParse(Environment.GetEnvironmentVariable("LUMILITE_PARENT_PID") ?? "", out pid)) return;
            bool alive;
            try { alive = !System.Diagnostics.Process.GetProcessById(pid).HasExited; } catch { alive = false; }
            if (!alive) EditorApplication.Exit(0);
        }

        static void Tick()
        {
            double now = EditorApplication.timeSinceStartup;
            CheckParent(now);
            if (now - lastBeat > 1)
            {
                lastBeat = now;
                try
                {
                    WriteAtomic(BeatPath, JsonUtility.ToJson(new Beat
                    {
                        pid = System.Diagnostics.Process.GetCurrentProcess().Id,
                        batch = Application.isBatchMode,
                        busy = File.Exists(CurrentPath),
                        playing = EditorApplication.isPlaying,
                        compiling = EditorApplication.isCompiling,
                    }));
                }
                catch { }
            }
            if (EditorApplication.isCompiling || EditorApplication.isUpdating) return;
            var cur = Load();
            if (cur != null) { Step(cur, now); return; }
            if (EditorApplication.isPlaying) return;  // your play session: wait for it to end
            string next = null;
            try { next = Directory.GetFiles(CmdDir, "*.json").OrderBy(f => File.GetLastWriteTimeUtc(f)).FirstOrDefault(); } catch { }
            if (next != null)
            {
                Cmd c;
                try { c = JsonUtility.FromJson<Cmd>(File.ReadAllText(next)); File.Delete(next); } catch { return; }
                c.stage = 0;
                c.since = now;
                try { File.Delete(LogPath); } catch { }
                Save(c);
                SessionState.SetFloat("lumilite.lastWork", (float)now);
                Step(c, now);
                return;
            }
            // a background Unity Lumilite started closes itself when it has had nothing to do for a while
            if (Application.isBatchMode)
            {
                int idle;
                if (!int.TryParse(Environment.GetEnvironmentVariable("LUMILITE_BRIDGE_IDLE") ?? "", out idle)) idle = 300;
                if (idle > 0 && now - SessionState.GetFloat("lumilite.lastWork", (float)now) > idle) EditorApplication.Exit(0);
            }
        }

        static bool DirtyScene(out string name)
        {
            for (int i = 0; i < EditorSceneManager.sceneCount; i++)
            {
                var s = EditorSceneManager.GetSceneAt(i);
                if (s.isDirty) { name = string.IsNullOrEmpty(s.path) ? "(untitled)" : s.path; return true; }
            }
            name = "";
            return false;
        }

        static void Step(Cmd c, double now)
        {
            switch (c.stage)
            {
                case 0:  // pick up changed files (and compile them)
                    c.stage = 1;
                    c.since = now;
                    Save(c);
                    AssetDatabase.Refresh();
                    return;
                case 1:
                {
                    if (now - c.since < 0.5) return;  // let a compile the refresh asked for get going
                    var compileErrors = File.Exists(CompilePath) ? File.ReadAllLines(CompilePath).Where(l => l.Trim().Length > 0).Distinct().ToArray() : new string[0];
                    if (compileErrors.Length == 0 && EditorUtility.scriptCompilationFailed)
                    {
                        // the errors came from a compile that ran before this bridge was listening (e.g. as Unity started):
                        // compile once more so they're caught
                        if (!c.recompiled)
                        {
                            c.recompiled = true;
                            c.since = now;
                            Save(c);
                            CompilationPipeline.RequestScriptCompilation();
                            return;
                        }
                        compileErrors = new[] { "The scripts don't compile (the details are in Unity's Console)." };
                    }
                    if (c.action == "check" || c.action == "refresh") { Finish(c, new Res { compileErrors = compileErrors }); return; }
                    if (compileErrors.Length > 0) { Finish(c, new Res { status = "error", error = "compile", compileErrors = compileErrors }); return; }
                    if (c.action == "quit")
                    {
                        Finish(c, new Res());
                        if (Application.isBatchMode) EditorApplication.Exit(0);
                        return;
                    }
                    string dirty;
                    if (!Application.isBatchMode && (c.action == "run" || c.action == "play" || c.action == "test") && DirtyScene(out dirty))
                    {
                        Finish(c, new Res { status = "error", error = "The scene " + dirty + " has unsaved changes in the Unity editor. Ask your user to save it (Ctrl+S) first, so this can't lose them." });
                        return;
                    }
                    if (c.action == "run")
                    {
                        var err = Util.Invoke(c.method);
                        Finish(c, new Res { status = err == null ? "ok" : "error", error = err ?? "" });
                        return;
                    }
                    if (c.action == "play" || c.action == "test")
                    {
                        if (EditorApplication.isPlaying) { Finish(c, new Res { status = "error", error = "The Unity editor is in play mode. Ask your user to stop it first." }); return; }
                        // the scene-building method runs first, on its own: inside the test run it would replace the scene the
                        // test runner prepared, and the test would never start
                        if (c.action == "play" && !string.IsNullOrEmpty(c.method))
                        {
                            var err = Util.Invoke(c.method);
                            if (err != null) { Finish(c, new Res { status = "error", error = "The build method " + c.method + " failed, so the scene wasn't played: " + err }); return; }
                        }
                        // entering play mode with an unsaved scene asks "save the changes?", and a background Unity has no
                        // one to answer: it would wait forever. Only Lumilite works in this one, so the changes are dropped.
                        string unsaved;
                        if (Application.isBatchMode && DirtyScene(out unsaved))
                        {
                            c.note = "The scene " + unsaved + " had unsaved changes (left by a build method that didn't save, or saved without a path), so they were dropped before playing. Save scenes in the build method with EditorSceneManager.SaveScene(scene, \"Assets/Scenes/Name.unity\").";
                            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
                        }
                        var filter = new Filter();
                        if (c.action == "play")
                        {
                            filter.testMode = TestMode.PlayMode;
                            filter.assemblyNames = new[] { "LumiliteProbe" };
                        }
                        else
                        {
                            filter.testMode = c.platform == "EditMode" ? TestMode.EditMode : TestMode.PlayMode;
                            if (!string.IsNullOrEmpty(c.filter)) filter.groupNames = new[] { Regex.Escape(c.filter) };
                        }
                        c.stage = 2;
                        c.since = now;
                        Save(c);
                        api.Execute(new ExecutionSettings(filter));
                        return;
                    }
                    Finish(c, new Res { status = "error", error = "unknown action " + c.action });
                    return;
                }
                default:  // a test run is going; RunFinished ends it
                {
                    int limit = c.limit > 0 ? c.limit : 900;
                    if (now - c.since > limit)
                    {
                        if (EditorApplication.isPlaying) EditorApplication.isPlaying = false;
                        Finish(c, new Res { status = "error", error = "it didn't finish within " + limit + "s, so it was stopped" });
                    }
                    return;
                }
            }
        }

        internal static void RunFinished(ITestResultAdaptor r)
        {
            var c = Load();
            if (c == null || c.stage != 2) return;  // your own test run
            var xml = Path.Combine(ResDir, c.id + ".xml");
            try { TestRunnerApi.SaveResultToFile(r, xml); } catch (Exception e) { Finish(c, new Res { status = "error", error = "couldn't save the test results: " + e.Message }); return; }
            Finish(c, new Res { xml = xml });
        }

        static void Finish(Cmd c, Res res)
        {
            if (string.IsNullOrEmpty(res.note)) res.note = c.note ?? "";
            res.id = c.id;
            res.action = c.action;
            var errors = new List<string>();
            var logged = new List<string>();
            try
            {
                string[] lines;
                lock (logLock) lines = File.Exists(LogPath) ? File.ReadAllLines(LogPath) : new string[0];
                foreach (var l in lines)
                {
                    var p = l.Split('\t');
                    if (p.Length < 2) continue;
                    var at = p.Length > 2 && p[2].Length > 0 ? " " + p[2] : "";
                    if (p[0] == "Log" || p[0] == "Warning") { if (logged.Count < 40) logged.Add(p[1]); }
                    else if (errors.Count < 20 && !errors.Contains(p[1] + at)) errors.Add(p[1] + at);
                }
            }
            catch { }
            res.errors = errors.ToArray();
            res.logged = logged.ToArray();
            try { WriteAtomic(Path.Combine(ResDir, c.id + ".json"), JsonUtility.ToJson(res)); } catch { }
            try { File.Delete(CurrentPath); } catch { }
            try { File.Delete(LogPath); } catch { }
            SessionState.SetFloat("lumilite.lastWork", (float)EditorApplication.timeSinceStartup);
        }

        class Callbacks : ICallbacks
        {
            public void RunStarted(ITestAdaptor t) { }
            public void RunFinished(ITestResultAdaptor r) { Bridge.RunFinished(r); }
            public void TestStarted(ITestAdaptor t) { }
            public void TestFinished(ITestResultAdaptor r) { }
        }
    }
}
