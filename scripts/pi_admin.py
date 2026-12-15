#!/usr/bin/python3 -I
"""pi-admin: what the Pi's own Lumilite may do as root, and nothing else.

Installed by hand, never by a release: sudo install -o root -g root -m 755 pi_admin.py /usr/local/sbin/pi-admin
Sudoers (visudo -f /etc/sudoers.d/lumilite-pi-admin):
    lumilite ALL=(root) NOPASSWD: /usr/local/sbin/pi-admin

The agent runs build and shell commands for its tasks, so these limits can't live in the app: they live here, owned
by root, and the lumilite user has no other way to root (no docker group, no other sudo).

Off limits, whatever the arguments:
  - dredge: its containers, compose projects, networks, volumes and files (and Portainer, which can stop its stacks)
  - anything that would interrupt them: reboot / shutdown / halt, the Docker daemon, the network stack, the firewall,
    SSH and Tailscale, package upgrades or removals (they can restart services)
  - root shells: no `docker run` / `create`, no exec into privileged containers or ones holding the Docker socket

More blocked words, one per line: /etc/pi-admin/blocked (root-owned). Every call is logged to the journal (pi-admin).
"""

import json
import os
import re
import subprocess
import sys
import syslog

BLOCKED = ["dredge", "portainer", "mariadb"]
EXTRA = "/etc/pi-admin/blocked"

# services the agent may not start/stop/restart: the network, remote access, Docker itself, the firewall
PROTECTED_UNITS = re.compile(
    r"^(ssh|sshd|networking|network-online|NetworkManager|dhcpcd|systemd-networkd|systemd-resolved|wpa_supplicant"
    r"|tailscaled|docker|containerd|ufw|nftables|iptables|systemd-logind|dbus|lumilite"
    r"|zramswap|systemd-zram-setup|dphys-swapfile|earlyoom|systemd-journald|systemd-udevd"
    r"|reboot|poweroff|halt|kexec|shutdown|rescue|emergency|sleep|suspend|hibernate)([.@-].*)?$"
)
PROTECTED_KINDS = (".target", ".mount", ".automount", ".swap", ".device", ".slice", ".scope", ".socket")
UNIT_RE = re.compile(r"^[A-Za-z0-9@_.:-]{1,100}$")
NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,100}$")
PKG_RE = re.compile(r"^[a-z0-9][a-z0-9+.-]{1,80}$")
# files the agent never reads through here: password hashes, private keys, other services' secrets
SECRET_PATHS = re.compile(
    r"^(/etc/shadow|/etc/gshadow|/etc/sudoers|/root/|/etc/ssh/ssh_host_.*_key$|.*/\.ssh/id_[^/]*$(?<!\.pub)"
    r"|/proc/(\d+|self|thread-self)/|/var/lib/docker/|/var/lib/containerd/|/run/containerd/|/run/docker)"
)
MAX_READ = 2_000_000
DRY_RUN = False   # --dry-run: check everything, then print the command instead of running it (for testing the limits)


def die(msg, code=2):
    syslog.syslog(syslog.LOG_WARNING, f"refused: {msg} :: {' '.join(sys.argv[1:])}")
    print(f"pi-admin: refused: {msg}", file=sys.stderr)
    sys.exit(code)


def blocked_words():
    words = list(BLOCKED)
    try:
        with open(EXTRA) as f:
            words += [w.strip().lower() for w in f if w.strip() and not w.startswith("#")]
    except OSError:
        pass
    return words


def check_text(*parts):
    t = " ".join(parts).lower()
    for w in blocked_words():
        if w in t:
            die(f"'{w}' is off limits")


def run(cmd, timeout=600):
    if DRY_RUN:
        print("would run: " + " ".join(cmd))
        sys.exit(0)
    syslog.syslog(syslog.LOG_INFO, "run: " + " ".join(cmd))
    try:
        r = subprocess.run(cmd, timeout=timeout)
    except subprocess.TimeoutExpired:
        die("timed out", 124)
    sys.exit(r.returncode)


def docker_inspect(name):
    r = subprocess.run(["docker", "inspect", name], capture_output=True, text=True)
    if r.returncode != 0:
        die(f"no container or object named {name}")
    return json.loads(r.stdout)[0]


def check_container(name, exec_into=False):
    if not NAME_RE.match(name):
        die("bad container name")
    check_text(name)
    c = docker_inspect(name)
    labels = (c.get("Config") or {}).get("Labels") or {}
    nets = ((c.get("NetworkSettings") or {}).get("Networks") or {}).keys()
    mounts = [m.get("Source", "") + " " + m.get("Name", "") for m in c.get("Mounts") or []]
    # the container's own name may be innocent while its stack, network or data is dredge's
    check_text(c.get("Name", ""), c.get("Config", {}).get("Image", ""), *labels.values(), *nets, *mounts)
    if exec_into:
        if (c.get("HostConfig") or {}).get("Privileged"):
            die("exec into a privileged container is a root shell on the Pi")
        if any("docker.sock" in m for m in mounts):
            die("exec into a container holding the Docker socket is a root shell on the Pi")
    return c


def writable_by_caller(path):
    """Could the user who ran sudo change this? (owner, group or other write, or an ACL entry granting write)"""
    import grp
    import pwd
    uid = int(os.environ.get("SUDO_UID", "-1"))
    st = os.stat(path)
    if st.st_uid == uid or st.st_mode & 0o002:
        return True
    if st.st_mode & 0o020:
        try:
            pw = pwd.getpwuid(uid)
            if pw.pw_gid == st.st_gid or pw.pw_name in grp.getgrgid(st.st_gid).gr_mem:
                return True
        except KeyError:
            pass
    if os.path.exists("/usr/bin/getfacl"):
        acl = subprocess.run(["getfacl", "-cp", path], capture_output=True, text=True).stdout
        for line in acl.splitlines():
            kind = line.split(":", 1)[0]
            if kind in ("user", "group") and not line.startswith(("user::", "group::")) and "w" in line.rsplit(":", 1)[-1]:
                return True
    return False


def check_compose_project(pdir):
    """Compose runs whatever its files say, as root: refuse a project the agent could have edited, or one about dredge."""
    path = pdir
    while True:
        if writable_by_caller(path):
            die(f"{path} can be changed by the agent, so compose there would run its own containers as root")
        parent = os.path.dirname(path)
        if parent == path:
            break
        path = parent
    for name in os.listdir(pdir):
        full = os.path.join(pdir, name)
        if os.path.isfile(full):
            if writable_by_caller(full):
                die(f"{full} can be changed by the agent")
            if name.endswith((".yml", ".yaml")):
                with open(full, errors="replace") as f:
                    check_text(f.read())


def cmd_docker(args):
    if not args:
        die("docker what?")
    sub, rest = args[0], args[1:]
    read_only = {"ps", "images", "stats", "df", "info", "version", "network", "volume", "events"}
    per_container = {"logs", "inspect", "top", "port", "diff", "restart", "start", "stop"}
    if sub in ("ps", "images", "df", "info", "version"):
        run(["docker", sub, *[a for a in rest if a.startswith("-") and NAME_RE.match(a.lstrip("-") or "x")]])
    if sub == "stats":
        run(["docker", "stats", "--no-stream"])
    if sub in ("network", "volume") and rest[:1] in (["ls"], ["inspect"]):
        for a in rest[1:]:
            check_text(a)
        run(["docker", sub, *rest])
    if sub in per_container:
        names, flags, i = [], [], 0
        with_value = ("--tail", "-n", "--since", "--until", "-t", "--time")
        while i < len(rest):
            a = rest[i]
            if a in with_value and i + 1 < len(rest):
                if not re.match(r"^[\w:.-]{1,40}$", rest[i + 1]):
                    die(f"bad value for {a}")
                flags += [a, rest[i + 1]]
                i += 2
                continue
            if a.startswith("-"):
                if not re.match(r"^--?(f|follow|timestamps|tail=\d+|since=[\w:.-]+|until=[\w:.-]+|time=\d+)$", a):
                    die(f"flag not allowed here: {a}")
                flags.append(a)
            else:
                names.append(a)
            i += 1
        if not names:
            die(f"docker {sub} needs a container")
        containers = [check_container(n) for n in names]
        if sub == "inspect":
            # environment variables often hold passwords and keys: names only
            for c in containers:
                cfg = c.get("Config") or {}
                cfg["Env"] = [e.split("=", 1)[0] + "=***" for e in cfg.get("Env") or []]
            print(json.dumps(containers, indent=2))
            sys.exit(0)
        run(["docker", sub, *flags, *names], timeout=120 if sub == "logs" else 300)
    if sub == "exec":
        # pi-admin docker exec <container> <command...>  (no -u root tricks needed: exec is as the container's user)
        if len(rest) < 2:
            die("docker exec <container> <command...>")
        name, command = rest[0], rest[1:]
        check_container(name, exec_into=True)
        check_text(*command)
        run(["docker", "exec", name, *command])
    if sub == "compose":
        # pi-admin docker compose <project dir> <ps|logs|restart|up|pull|config> [service]
        if len(rest) < 2:
            die("docker compose <project dir> <command> [services]")
        pdir, op, services = os.path.realpath(rest[0]), rest[1], rest[2:]
        check_text(pdir, *services)
        if op not in ("ps", "logs", "restart", "up", "pull", "config", "stop", "start"):
            die(f"compose {op} not allowed")
        if not os.path.isdir(pdir):
            die("no such project folder")
        check_compose_project(pdir)
        extra = ["-d"] if op == "up" else (["--tail", "200"] if op == "logs" else [])
        for s in services:
            if not NAME_RE.match(s):
                die("bad service name")
        run(["docker", "compose", "--project-directory", pdir, op, *extra, *services])
    die(f"docker {sub} not allowed (run/create/rm/prune/system/network changes are root or dredge risks)")


def cmd_systemctl(args):
    if len(args) < 1:
        die("systemctl what?")
    op, units = args[0], args[1:]
    if op in ("status", "is-active", "is-enabled", "is-failed", "list-units", "list-timers", "--failed", "show", "cat"):
        for u in units:
            if not UNIT_RE.match(u) and not u.startswith("-"):
                die("bad unit name")
        run(["systemctl", "--no-pager", op, *units])
    if op in ("restart", "start", "stop", "reload", "reset-failed"):
        if not units:
            die(f"systemctl {op} needs a unit")
        for u in units:
            if not UNIT_RE.match(u):
                die("bad unit name")
            check_text(u)
            if PROTECTED_UNITS.match(u) or u.endswith(PROTECTED_KINDS):
                die(f"{u} keeps the Pi reachable or running for everything else")
        run(["systemctl", op, *units])
    if op == "daemon-reload":
        run(["systemctl", "daemon-reload"])
    die(f"systemctl {op} not allowed (power, isolate, mask/disable of system units)")


def cmd_journal(args):
    unit = args[0] if args else ""
    lines = args[1] if len(args) > 1 and args[1].isdigit() else "200"
    cmd = ["journalctl", "--no-pager", "-n", lines]
    if unit:
        if not UNIT_RE.match(unit):
            die("bad unit name")
        check_text(unit)
        cmd += ["-u", unit]
    run(cmd, timeout=60)


def cmd_read(args):
    if len(args) != 1:
        die("read <path>")
    p = os.path.realpath(args[0])
    check_text(p)
    if SECRET_PATHS.match(p):
        die("secrets and private keys are not read through here")
    try:
        if os.path.isdir(p):
            for name in sorted(os.listdir(p)):
                full = os.path.join(p, name)
                print(("d " if os.path.isdir(full) else "  ") + name)
            sys.exit(0)
        with open(p, "rb") as f:
            data = f.read(MAX_READ + 1)
    except OSError as e:
        die(str(e), 1)
    sys.stdout.buffer.write(data[:MAX_READ])
    if len(data) > MAX_READ:
        print(f"\n[pi-admin: cut at {MAX_READ} bytes]")
    sys.exit(0)


def cmd_apt(args):
    if not args or args[0] != "install":
        die("only `apt install <packages>` (no remove/upgrade: they restart services)")
    pkgs = args[1:]
    if not pkgs or not all(PKG_RE.match(p) for p in pkgs):
        die("bad package name")
    check_text(*pkgs)
    os.environ["DEBIAN_FRONTEND"] = "noninteractive"
    sim = subprocess.run(["apt-get", "-s", "install", "--no-upgrade", *pkgs], capture_output=True, text=True)
    if sim.returncode != 0:
        print(sim.stdout[-2000:], sim.stderr[-2000:], file=sys.stderr)
        die("apt can't install that as asked", 1)
    upgrades = [l.split()[1] for l in sim.stdout.splitlines() if l.startswith("Inst ") and " [" in l]
    removals = [l.split()[1] for l in sim.stdout.splitlines() if l.startswith("Remv ")]
    if upgrades or removals:
        die("it would upgrade or remove installed packages (" + " ".join(upgrades + removals)[:300] + "), which can restart services")
    # --no-upgrade: never upgrade something already installed (docker, systemd...) as a side effect
    run(["apt-get", "install", "-y", "--no-upgrade", "-o", "Dpkg::Options::=--force-confold", *pkgs], timeout=1800)


def cmd_info(_args):
    for c in (["uptime"], ["free", "-m"], ["df", "-h", "-x", "tmpfs", "-x", "devtmpfs"], ["systemctl", "--no-pager", "--failed"],
              ["ufw", "status", "numbered"], ["cat", "/proc/swaps"]):
        print("$ " + " ".join(c), flush=True)
        subprocess.run(c)
    sys.exit(0)


COMMANDS = {
    "docker": cmd_docker,
    "systemctl": cmd_systemctl,
    "journal": cmd_journal,
    "dmesg": lambda a: run(["dmesg", "--ctime", "--level=err,warn"], 30),
    "read": cmd_read,
    "apt": cmd_apt,
    "info": cmd_info,
}

USAGE = """pi-admin: root actions for the Pi's Lumilite, with dredge and anything that could interrupt it off limits.
  info                                     uptime, memory, disks, failed units, firewall, swap
  journal [unit] [lines]                   the journal (whole system, or one unit)
  dmesg                                    kernel errors and warnings
  read <path>                              read any file or list any folder (not secrets/keys, not dredge)
  systemctl status|show|cat|list-units|--failed [units]
  systemctl restart|start|stop|reload|reset-failed <units>   (not network, SSH, Tailscale, Docker, firewall, power)
  systemctl daemon-reload
  docker ps|images|stats|df|info|version
  docker logs|inspect|top|port|diff|restart|start|stop <container> [--tail N]
  docker exec <container> <command...>     (not privileged containers or ones holding the Docker socket)
  docker network|volume ls|inspect [name]
  docker compose <project dir> ps|logs|restart|up|pull|config|stop|start [services]
  apt install <packages>                   (never upgrades or removes)
"""


def main():
    syslog.openlog("pi-admin", syslog.LOG_PID, syslog.LOG_AUTH)
    if os.geteuid() != 0:
        die("run me with sudo")
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help", "help"):
        print(USAGE)
        sys.exit(0)
    argv = sys.argv[1:]
    if argv and argv[0] == "--dry-run":
        global DRY_RUN
        DRY_RUN, argv = True, argv[1:]
    if not argv:
        die("what?")
    cmd, args = argv[0], argv[1:]
    if cmd not in COMMANDS:
        die(f"unknown command {cmd} (see pi-admin help)")
    COMMANDS[cmd](args)


if __name__ == "__main__":
    main()
