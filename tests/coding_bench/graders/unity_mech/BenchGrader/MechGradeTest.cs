// Grader for unity_mech, copied into the workspace only when grading (by unity_mech.py) and run as a PlayMode test.
// Plays Assets/Scenes/Main.unity, holds W toward the wall at z = 15 and watches the object named "Mech".
// Writes its checks to the file BENCH_GRADE_OUT names; the test itself always passes.
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using NUnit.Framework;
#if UNITY_EDITOR
using UnityEditor.SceneManagement;
#endif
using UnityEngine;
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.LowLevel;
using UnityEngine.SceneManagement;
using UnityEngine.TestTools;

public class MechGradeTest
{
    readonly List<string> checks = new List<string>();
    int errors;
    string firstError = "";

    void Check(string name, bool ok, object detail = null)
    {
        string esc(string s) => (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", " ");
        checks.Add($"{{\"name\":\"{esc(name)}\",\"ok\":{(ok ? "true" : "false")},\"detail\":\"{esc(detail?.ToString())}\"}}");
    }

    void OnLog(string msg, string stack, LogType type)
    {
        if (type == LogType.Error || type == LogType.Exception) { errors++; if (firstError == "") firstError = msg; }
    }

    static bool IsLeg(Transform t) => t.name.ToLowerInvariant().Contains("leg");

    [UnityTest]
    public IEnumerator Grade()
    {
        LogAssert.ignoreFailingMessages = true;
        Application.logMessageReceived += OnLog;
        try
        {
#if UNITY_EDITOR
            yield return EditorSceneManager.LoadSceneAsyncInPlayMode("Assets/Scenes/Main.unity", new LoadSceneParameters(LoadSceneMode.Single));
#else
            yield return SceneManager.LoadSceneAsync("Main");
#endif
            for (int i = 0; i < 10; i++) yield return null;
            var mech = SceneManager.GetActiveScene().GetRootGameObjects().SelectMany(g => g.GetComponentsInChildren<Transform>(true))
                .FirstOrDefault(t => t.name == "Mech")?.gameObject;
            Check("the scene has a GameObject named Mech", mech != null);
            if (mech == null) yield break;
            Check("mech has a Rigidbody or CharacterController", mech.GetComponent<Rigidbody>() || mech.GetComponent<CharacterController>());
            var legs = new List<Transform>();
            var stack = new Stack<Transform>(mech.transform.Cast<Transform>());
            while (stack.Count > 0)
            {
                var t = stack.Pop();
                if (IsLeg(t)) legs.Add(t); else foreach (Transform c in t) stack.Push(c);
            }
            Check("four or more legs (children named *Leg*)", legs.Count >= 4, $"{legs.Count}: {string.Join(", ", legs.Select(l => l.name))}");
            var parts = mech.GetComponentsInChildren<Renderer>().Length;
            Check("built from several visible parts", parts >= 5, parts);
            Check("a camera follows the mech", Object.FindObjectsByType<Camera>(FindObjectsSortMode.None).Length > 0);
            var legParts = legs.SelectMany(l => l.GetComponentsInChildren<Transform>()).ToList();

            // batch mode has no window focus: without this the Input System drops the key presses below
            Application.runInBackground = true;
            InputSystem.settings.backgroundBehavior = InputSettings.BackgroundBehavior.IgnoreFocus;
#if UNITY_EDITOR
            InputSystem.settings.editorInputBehaviorInPlayMode = InputSettings.EditorInputBehaviorInPlayMode.AllDeviceInputAlwaysGoesToGameView;
#endif
            var kb = InputSystem.GetDevice<Keyboard>() ?? InputSystem.AddDevice<Keyboard>();
            kb.MakeCurrent();
            InputSystem.QueueStateEvent(kb, new KeyboardState(Key.W));
            yield return null;
            Vector3 start = mech.transform.position;
            float maxUp = float.MinValue, minY = float.MaxValue, t0 = Time.time;
            bool walkedChecked = false, legMoved = false;
            Dictionary<Transform, Matrix4x4> pose = null;
            while (Time.time - t0 < 16f && mech != null)
            {
                InputSystem.QueueStateEvent(kb, new KeyboardState(Key.W));  // keep it held (some code reads wasPressed)
                var p = mech.transform.position;
                maxUp = Mathf.Max(maxUp, p.y - start.y);
                minY = Mathf.Min(minY, p.y);
                float el = Time.time - t0;
                if (el > 0.5f && pose == null)
                    pose = legParts.ToDictionary(x => x, x => mech.transform.worldToLocalMatrix * x.localToWorldMatrix);
                else if (pose != null && !legMoved)
                    foreach (var x in legParts)
                    {
                        if (x == null) continue;
                        var now = mech.transform.worldToLocalMatrix * x.localToWorldMatrix;
                        var was = pose[x];
                        if (Vector3.Distance(now.GetColumn(3), was.GetColumn(3)) > 0.03f || Quaternion.Angle(now.rotation, was.rotation) > 2f) { legMoved = true; break; }
                    }
                if (el > 2.5f && !walkedChecked)
                {
                    walkedChecked = true;
                    float flat = new Vector2(p.x - start.x, p.z - start.z).magnitude;
                    float toward = p.z - start.z;  // the wall is at +Z
                    Check("walks forward when W is held", toward > 1.5f || maxUp > 1f, $"{toward:F2} m toward the wall ({flat:F2} m in all) in 2.5 s");
                }
                yield return null;
            }
            InputSystem.QueueStateEvent(kb, new KeyboardState());
            Check("legs move while walking", legMoved);
            Check("climbs the wall (rises 4 m or more)", maxUp >= 4f, $"highest {maxUp:F2} m above start");
            Check("doesn't fall through the floor", minY > -2f, $"lowest y {minY:F2}");
        }
        finally
        {
            Application.logMessageReceived -= OnLog;
            Check("no errors or exceptions while playing", errors == 0, errors == 0 ? "" : $"{errors}: {firstError}");
            // not the project's Temp/: Unity deletes it on exit
            var outPath = System.Environment.GetEnvironmentVariable("BENCH_GRADE_OUT") ?? "bench_grade.json";
            File.WriteAllText(outPath, "[" + string.Join(",", checks) + "]");
        }
    }
}
