# Screenshot of a godot_mech workspace as it is now: plays res://main.tscn for a moment with move_forward held and
# saves the view. Run windowed (not headless) from outside the workspace:
#   godot --path <ws> --resolution 960x540 --script snap_godot.gd -- <out.png>
extends SceneTree

var frames := 0
var out := ""
var shot_at := 90


func _initialize() -> void:
	var args := OS.get_cmdline_user_args()
	out = args[0] if args.size() > 0 else "user://snap.png"
	if args.size() > 1:
		shot_at = int(args[1])  # frames of move_forward before the picture (default 90, 1.5 s)
	var main: Node = load("res://main.tscn").instantiate()
	root.add_child(main)
	var cam := root.get_camera_3d()
	if cam == null:
		cam = Camera3D.new()  # no camera of its own yet: an overview of the arena
		main.add_child(cam)
		cam.look_at_from_position(Vector3(14, 9, 10), Vector3(0, 2, -8))
		cam.current = true
	Input.action_press("move_forward")


func _process(_delta: float) -> bool:
	frames += 1
	if frames == shot_at:
		Input.action_release("move_forward")
		root.get_texture().get_image().save_png(out)
		return true
	return false
