// Lumilite's play probe (written by Lumilite; safe to delete -- it puts it back when it needs it).
// Lumilite's unity tool runs this one test to play a scene with keys held and report what happened. It reads what to do
// from Library/Lumilite/probe.json, which only exists while Lumilite is running it, so in your own test runs it is skipped.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using NUnit.Framework;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.TestTools;
#if LUMILITE_INPUT_SYSTEM
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.LowLevel;
#endif

namespace Lumilite
{
    [Serializable]
    public class ProbeParams
    {
        public string scene = "";
        public float seconds = 5;
        public string[] keys = new string[0];
        public string watch = "";
        public int shots = 2;
        public string outDir = "";
    }

    public class Probe
    {
        public static ProbeParams Params()
        {
            var f = Path.Combine("Library", "Lumilite", "probe.json");
            return File.Exists(f) ? JsonUtility.FromJson<ProbeParams>(File.ReadAllText(f)) : null;
        }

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

        static string Vec(Vector3 v) => string.Format(CultureInfo.InvariantCulture, "[{0:0.##},{1:0.##},{2:0.##}]", v.x, v.y, v.z);
        static string Esc(string s) => (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", " ").Replace("\r", " ").Replace("\t", " ");
        static string Str(string s) => "\"" + Esc(s) + "\"";
        static string PathOf(Transform t) { var s = t.name; while (t.parent != null) { t = t.parent; s = t.name + "/" + s; } return s; }
        static string List(IEnumerable<string> items) { var b = new StringBuilder(); foreach (var i in items) { if (b.Length > 0) b.Append(','); b.Append(Str(i)); } return "[" + b + "]"; }

        static void Shot(string file, Transform focus)
        {
            Camera cam = Camera.main;
            if (cam == null || !cam.isActiveAndEnabled)
                foreach (var c in UnityEngine.Object.FindObjectsByType<Camera>(FindObjectsSortMode.None)) if (c.isActiveAndEnabled) { cam = c; break; }
            GameObject temp = null;
            if (cam == null)
            {
                temp = new GameObject("LumiliteProbeCamera");
                cam = temp.AddComponent<Camera>();
                var at = focus != null ? focus.position : Vector3.zero;
                cam.transform.position = at + new Vector3(8, 6, -10);
                cam.transform.LookAt(at);
            }
            var rt = new RenderTexture(960, 540, 24);
            var old = cam.targetTexture;
            cam.targetTexture = rt;
            cam.Render();
            cam.targetTexture = old;
            var prev = RenderTexture.active;
            RenderTexture.active = rt;
            var tex = new Texture2D(960, 540, TextureFormat.RGB24, false);
            tex.ReadPixels(new Rect(0, 0, 960, 540), 0, 0);
            tex.Apply();
            RenderTexture.active = prev;
            File.WriteAllBytes(file, tex.EncodeToPNG());
            UnityEngine.Object.Destroy(rt);
            UnityEngine.Object.Destroy(tex);
            if (temp != null) UnityEngine.Object.Destroy(temp);
        }

        [UnityTest]
        public IEnumerator Play()
        {
            var p = Params();
            if (p == null) { Assert.Ignore("Lumilite's play probe: only Lumilite runs it."); yield break; }
            // the game's own errors are part of what's reported: without this the test runner stops the play at the first one
            LogAssert.ignoreFailingMessages = true;
            Directory.CreateDirectory(p.outDir);
            var resultPath = Path.Combine(p.outDir, "result.json");
            var errors = new List<string>();
            var said = new List<string>();
            Application.LogCallback onLog = (msg, stack, type) =>
            {
                if (type == LogType.Log || type == LogType.Warning) { if (said.Count < 40) said.Add(msg); return; }
                { var e = type + ": " + msg + " " + Where(stack); if (errors.Count < 200 && (errors.Count < 20 || errors.Contains(e))) errors.Add(e); }
            };
            Application.logMessageReceived += onLog;
#if UNITY_EDITOR
            yield return UnityEditor.SceneManagement.EditorSceneManager.LoadSceneAsyncInPlayMode(p.scene, new LoadSceneParameters(LoadSceneMode.Single));
#else
            yield return SceneManager.LoadSceneAsync(Path.GetFileNameWithoutExtension(p.scene));
#endif
            for (int i = 0; i < 5; i++) yield return null;

            Transform watch = null;
            if (!string.IsNullOrEmpty(p.watch)) { var g = GameObject.Find(p.watch); if (g != null) watch = g.transform; }
            else { var tagged = GameObject.FindWithTag("Player"); if (tagged != null) watch = tagged.transform; }

            var roots = new List<Transform>();
            foreach (var go in SceneManager.GetActiveScene().GetRootGameObjects()) roots.Add(go.transform);
            var rootStart = new Dictionary<Transform, Vector3>();
            foreach (var r in roots) rootStart[r] = r.position;

            var parts = new List<Transform>();
            var partStart = new Dictionary<Transform, Matrix4x4>();
            var partMove = new Dictionary<Transform, float>();
            if (watch != null)
                foreach (var t in watch.GetComponentsInChildren<Transform>()) if (t != watch) { parts.Add(t); partStart[t] = Matrix4x4.TRS(t.localPosition, t.localRotation, Vector3.one); partMove[t] = 0; }

            var pressed = new List<string>();
#if LUMILITE_INPUT_SYSTEM
            Keyboard kb = null;
            var keyList = new List<Key>();
            foreach (var k in p.keys) { Key key; if (Enum.TryParse(k, true, out key)) { keyList.Add(key); pressed.Add(k); } }
            var held = new KeyboardState(keyList.ToArray());
            if (keyList.Count > 0)
            {
                Application.runInBackground = true;
                InputSystem.settings.backgroundBehavior = InputSettings.BackgroundBehavior.IgnoreFocus;
#if UNITY_EDITOR
                InputSystem.settings.editorInputBehaviorInPlayMode = InputSettings.EditorInputBehaviorInPlayMode.AllDeviceInputAlwaysGoesToGameView;
#endif
                // a keyboard of its own for each play: one left over from an earlier play in the same editor no longer
                // reaches the game
                kb = InputSystem.AddDevice<Keyboard>("LumiliteKeyboard");
                kb.MakeCurrent();
            }
#endif
            float seconds = Mathf.Clamp(p.seconds, 0.5f, 30f);
            var shotAt = new List<float>();
            for (int i = 1; i <= p.shots; i++) shotAt.Add(seconds * i / p.shots);
            var shotFiles = new List<string>();
            var track = new StringBuilder();
            float nextSample = 0, t0 = Time.time;
            Vector3 startPos = watch != null ? watch.position : Vector3.zero;
            float minY = startPos.y, maxY = startPos.y;
            while (Time.time - t0 < seconds)
            {
#if LUMILITE_INPUT_SYSTEM
                if (kb != null) InputSystem.QueueStateEvent(kb, held);
#endif
                yield return null;
                float t = Time.time - t0;
                if (watch != null)
                {
                    minY = Mathf.Min(minY, watch.position.y);
                    maxY = Mathf.Max(maxY, watch.position.y);
                    foreach (var part in parts)
                    {
                        if (part == null) continue;
                        var was = partStart[part];
                        float d = Mathf.Max(Vector3.Distance(part.localPosition, (Vector3)was.GetColumn(3)), Quaternion.Angle(part.localRotation, was.rotation) / 90f);
                        if (d > partMove[part]) partMove[part] = d;
                    }
                    if (t >= nextSample)
                    {
                        if (track.Length > 0) track.Append(',');
                        track.Append(string.Format(CultureInfo.InvariantCulture, "{{\"t\":{0:0.0},\"pos\":{1},\"up\":{2},\"forward\":{3}}}", t, Vec(watch.position), Vec(watch.up), Vec(watch.forward)));
                        nextSample += Mathf.Max(0.5f, seconds / 12f);
                    }
                }
                if (shotAt.Count > 0 && t >= shotAt[0])
                {
                    shotAt.RemoveAt(0);
                    var f = Path.Combine(p.outDir, "shot" + shotFiles.Count + ".png");
                    try { Shot(f, watch); shotFiles.Add(string.Format(CultureInfo.InvariantCulture, "{{\"file\":{0},\"t\":{1:0.0}}}", Str(f), t)); }
                    catch (Exception e) { errors.Add("screenshot failed: " + e.Message); }
                }
            }
#if LUMILITE_INPUT_SYSTEM
            if (kb != null) { InputSystem.QueueStateEvent(kb, new KeyboardState()); InputSystem.Update(); InputSystem.RemoveDevice(kb); }
#endif
            Application.logMessageReceived -= onLog;

            var moved = new List<string>();
            foreach (var r in roots)
            {
                if (r == null) continue;
                if (Vector3.Distance(r.position, rootStart[r]) > 0.05f)
                    moved.Add(r.name + " " + Vec(rootStart[r]) + "→" + Vec(r.position));
            }
            var animated = new List<string>();
            var still = new List<string>();
            foreach (var part in parts) { if (part == null) continue; (partMove[part] > 0.02f ? animated : still).Add(PathOf(part)); }
            var cams = new List<string>();
            foreach (var c in UnityEngine.Object.FindObjectsByType<Camera>(FindObjectsSortMode.None)) cams.Add(PathOf(c.transform) + (c.isActiveAndEnabled ? "" : " (disabled)"));
            var comps = new List<string>();
            if (watch != null) foreach (var c in watch.GetComponents<Component>()) if (c != null) comps.Add(c.GetType().Name);

            var sb = new StringBuilder("{");
            sb.Append("\"scene\":" + Str(SceneManager.GetActiveScene().path) + ",");
            sb.Append("\"keys\":" + List(pressed) + ",");
            sb.Append("\"watch\":" + (watch != null ? Str(PathOf(watch)) : "null") + ",");
            if (watch != null)
            {
                sb.Append("\"start\":" + Vec(startPos) + ",\"end\":" + Vec(watch.position) + ",");
                sb.Append(string.Format(CultureInfo.InvariantCulture, "\"minY\":{0:0.##},\"maxY\":{1:0.##},", minY, maxY));
                sb.Append("\"components\":" + List(comps) + ",");
            }
            sb.Append("\"track\":[" + track + "],");
            sb.Append("\"moved\":" + List(moved) + ",");
            sb.Append("\"animated\":" + List(animated) + ",");
            sb.Append("\"still\":" + List(still) + ",");
            sb.Append("\"cameras\":" + List(cams) + ",");
            sb.Append("\"shots\":[" + string.Join(",", shotFiles) + "],");
            sb.Append("\"errors\":" + List(errors) + ",\"logged\":" + List(said) + "}");
            File.WriteAllText(resultPath, sb.ToString());
        }
    }
}
