"""Writes a ~30 MB server log with one real problem buried in noise (run by the bench before the agent starts)."""
import os, random, sys
ws = sys.argv[1]
random.seed(7)
os.makedirs(os.path.join(ws, "logs"), exist_ok=True)
noise = ["INFO net: player %d connected", "INFO world: autosave at tick %d", "DEBUG combat: hit roll %d", "INFO net: player %d moved zone",
         "WARNING net: slow packet from player %d (%d ms)", "DEBUG ai: path recomputed for npc %d", "INFO chat: message from player %d"]
with open(os.path.join(ws, "logs", "server.log"), "w", encoding="utf-8") as f:
    t = 0
    for boot in range(40):
        f.write(f"2026-12-{1 + boot % 9:02d} 08:00:00 INFO server: starting (boot {boot})\n")
        f.write("2026-12-01 08:00:01 ERROR world: failed to load items: KeyError('durability')\n")
        f.write("2026-12-01 08:00:01 INFO world: world started with 0 items\n")
        for _ in range(9000):
            t += 1
            n = random.choice(noise)
            f.write("2026-12-01 08:%02d:%02d " % (t // 60 % 60, t % 60) + (n % ((t % 900,) if n.count("%d") == 1 else (t % 900, random.randint(200, 900)))) + "\n")
            if random.random() < 0.004:
                f.write("2026-12-01 08:00:00 ERROR net: handshake refused for player %d (client protocol version 4)\n" % random.randint(1, 900))
            if random.random() < 0.0004:
                f.write("2026-12-01 08:00:00 ERROR combat: weapon None for player %d\n" % random.randint(1, 900))
