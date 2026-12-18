// Builds the unity_mech arena once, when make_fixture.py makes the fixture (never part of the fixture itself):
// a floor, an orange wall 15 m ahead of PlayerSpawn (+Z), a sun. Run with -executeMethod BenchArena.Build.
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class BenchArena
{
    static Material Mat(string name, Color c)
    {
        var m = new Material(Shader.Find("Standard")) { color = c };
        AssetDatabase.CreateAsset(m, $"Assets/Materials/{name}.mat");
        return m;
    }

    public static void Build()
    {
        AssetDatabase.CreateFolder("Assets", "Materials");
        AssetDatabase.CreateFolder("Assets", "Scenes");
        var scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
        foreach (var go in scene.GetRootGameObjects())
            if (go.GetComponent<Camera>()) Object.DestroyImmediate(go);  // the mech brings its own camera
            else if (go.GetComponent<Light>()) go.name = "Sun";
        var floor = GameObject.CreatePrimitive(PrimitiveType.Cube);
        floor.name = "Floor";
        floor.transform.position = new Vector3(0, -0.5f, 0);
        floor.transform.localScale = new Vector3(60, 1, 60);
        floor.GetComponent<Renderer>().sharedMaterial = Mat("Floor", new Color(0.32f, 0.36f, 0.4f));
        var wall = GameObject.CreatePrimitive(PrimitiveType.Cube);
        wall.name = "Wall";
        wall.transform.position = new Vector3(0, 5, 15.5f);
        wall.transform.localScale = new Vector3(30, 10, 1);
        wall.GetComponent<Renderer>().sharedMaterial = Mat("Wall", new Color(0.85f, 0.5f, 0.2f));
        var spawn = new GameObject("PlayerSpawn");
        spawn.transform.position = new Vector3(0, 0.1f, 0);
        EditorSceneManager.SaveScene(scene, "Assets/Scenes/Main.unity");
        EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene("Assets/Scenes/Main.unity", true) };
        AssetDatabase.SaveAssets();
    }
}
