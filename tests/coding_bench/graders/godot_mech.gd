# Grader for the godot_mech task, run from outside the workspace:
#   godot --headless --path <ws> --fixed-fps 60 --script <this file>
# Plays res://main.tscn, holds move_forward toward the wall at z = -15 and watches the mech. Prints one line,
# GRADE_JSON [...checks...], that godot_mech.py reads.
extends SceneTree

const MECH_SCENE := "res://mech/mech.tscn"
const RUN_SECONDS := 16.0
const ALL := ["mech scene res://mech/mech.tscn loads", "main.tscn has the mech in it", "mech root is a physics body",
	"four or more legs (nodes named *Leg*)", "built from several visible parts", "a camera follows the mech",
	"walks forward when move_forward is held", "legs move while walking", "climbs the wall (rises 4 m or more)",
	"doesn't fall through the floor"]

var checks := []
var mech: Node3D
var t := 0.0
var start := Vector3.ZERO
var max_up := -INF
var min_y := INF
var leg_parts := []
var leg_pose := {}
var leg_moved := false
var walked_checked := false
var done := false


func check(name: String, ok: bool, detail = "") -> void:
	checks.append({"name": name, "ok": ok, "detail": str(detail)})


func finish() -> void:
	if done:
		return
	done = true
	Input.action_release("move_forward")
	var have := checks.map(func(c): return c["name"])
	for name in ALL:
		if not name in have:
			check(name, false, "not reached")
	print("GRADE_JSON " + JSON.stringify(checks))
	quit()


func _initialize() -> void:
	var packed = load(MECH_SCENE) if ResourceLoader.exists(MECH_SCENE) else null
	check("mech scene res://mech/mech.tscn loads", packed != null)
	var main_packed = load("res://main.tscn")
	var main: Node = main_packed.instantiate()
	root.add_child(main)
	mech = _find_mech(main)
	if mech == null and packed != null:
		# not placed in main.tscn: still test the mech itself, at the spawn point
		mech = packed.instantiate()
		main.add_child(mech)
		var spawn = main.get_node_or_null("PlayerSpawn")
		if spawn:
			mech.global_transform = spawn.global_transform
		check("main.tscn has the mech in it", false, "not found; tested an instance placed at PlayerSpawn")
	else:
		check("main.tscn has the mech in it", mech != null)
	if mech == null:
		finish()
		return
	check("mech root is a physics body", mech is PhysicsBody3D, mech.get_class())
	var legs := _legs(mech)
	check("four or more legs (nodes named *Leg*)", legs.size() >= 4, "%d: %s" % [legs.size(), legs.map(func(n): return n.name)])
	for l in legs:
		leg_parts.append(l)
		for d in _descendants(l):
			if d is Node3D:
				leg_parts.append(d)
	var parts := 0
	for d in _descendants(mech):
		if d is MeshInstance3D or d is CSGShape3D:
			parts += 1
	check("built from several visible parts", parts >= 5, parts)
	var cams := _descendants(main).filter(func(n): return n is Camera3D)
	check("a camera follows the mech", cams.size() > 0, cams.size())
	Input.action_press("move_forward")


func _physics_process(delta: float) -> bool:
	if done or mech == null or not is_instance_valid(mech):
		if not done:
			check("mech still exists", false)
			finish()
		return done
	t += delta
	if t < 0.25:
		start = mech.global_position
		return false
	var p := mech.global_position
	max_up = max(max_up, p.y - start.y)
	min_y = min(min_y, p.y)
	if t >= 0.5 and leg_pose.is_empty():
		for n in leg_parts:
			leg_pose[n] = mech.global_transform.affine_inverse() * n.global_transform
	elif not leg_pose.is_empty() and not leg_moved:
		for n in leg_parts:
			if not is_instance_valid(n):
				continue
			var now: Transform3D = mech.global_transform.affine_inverse() * n.global_transform
			var was: Transform3D = leg_pose[n]
			if now.origin.distance_to(was.origin) > 0.03 or not now.basis.is_equal_approx(was.basis):
				leg_moved = true
				break
	if t >= 2.5 and not walked_checked:
		walked_checked = true
		var flat := Vector2(p.x - start.x, p.z - start.z).length()
		var toward := start.z - p.z  # the wall is at -Z
		check("walks forward when move_forward is held", toward > 1.5 or max_up > 1.0,
			"%.2f m toward the wall (%.2f m in all) in 2.25 s" % [toward, flat])
	if t >= RUN_SECONDS:
		check("legs move while walking", leg_moved)
		check("climbs the wall (rises 4 m or more)", max_up >= 4.0, "highest %.2f m above start" % max_up)
		check("doesn't fall through the floor", min_y > -2.0, "lowest y %.2f" % min_y)
		finish()
	return done


func _find_mech(n: Node) -> Node3D:
	if n.scene_file_path == MECH_SCENE and n is Node3D:
		return n
	for c in n.get_children():
		var m = _find_mech(c)
		if m:
			return m
	return null


func _legs(m: Node) -> Array:
	var out := []
	var stack := m.get_children()
	while stack.size() > 0:
		var n = stack.pop_front()
		if "leg" in String(n.name).to_lower():
			out.append(n)  # its children are parts of this leg, not more legs
		else:
			stack.append_array(n.get_children())
	return out


func _descendants(n: Node) -> Array:
	var out := []
	for c in n.get_children():
		out.append(c)
		out.append_array(_descendants(c))
	return out
