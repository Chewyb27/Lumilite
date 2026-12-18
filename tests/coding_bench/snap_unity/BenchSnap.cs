// Screenshot of a unity_mech workspace as it is now, for snapper.py. It lives only in snapper's mirror of the
// project (never in the workspace). -executeMethod BenchSnap.Shot -snapOut <png>
using System;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class BenchSnap
{
    public static void Shot()
    {
        var args = Environment.GetCommandLineArgs();
        var i = Array.IndexOf(args, "-snapOut");
        var outPath = i >= 0 && i + 1 < args.Length ? args[i + 1] : "snap.png";
        EditorSceneManager.OpenScene("Assets/Scenes/Main.unity");
        Camera cam = null;
        foreach (var c in UnityEngine.Object.FindObjectsByType<Camera>(FindObjectsSortMode.None))
            if (c.enabled) { cam = c; break; }
        bool own = cam == null;
        if (own)
        {
            cam = new GameObject("BenchSnapCamera").AddComponent<Camera>();  // overview when it has none yet
            cam.transform.position = new Vector3(14, 9, -10);
            cam.transform.LookAt(new Vector3(0, 2, 8));
        }
        var rt = new RenderTexture(960, 540, 24);
        var prev = cam.targetTexture;
        cam.targetTexture = rt;
        cam.Render();
        RenderTexture.active = rt;
        var tex = new Texture2D(960, 540, TextureFormat.RGB24, false);
        tex.ReadPixels(new Rect(0, 0, 960, 540), 0, 0);
        tex.Apply();
        System.IO.File.WriteAllBytes(outPath, tex.EncodeToPNG());
        cam.targetTexture = prev;
        RenderTexture.active = null;
    }
}
