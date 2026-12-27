#!/usr/bin/env python3
"""The README's line, from the published release, on systems with nothing of
Piri and over piri-lite 0.6.5. A trial for its own branch."""
import importlib.util, os, subprocess, sys, time
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("li", f"{here}/linux-install.py")
li = importlib.util.module_from_spec(spec); spec.loader.exec_module(li)
NEW, LINE = sys.argv[1], "https://github.com/mehrtat/piri/releases/latest/download/install.sh"
li.docker("network", "create", "--subnet", li.SUBNET, li.NETWORK)

def machine(system, kind):
    m = li.Machine(system, kind); m.build() if kind == "fresh" else None; m.boot(); return m

for system in ("debian:12", "fedora:43", "opensuse/leap:15.6"):
    m = machine(system, "fresh")
    began = time.monotonic()
    out = m.ok("the README's line installs the release", f"{m.get} {LINE} | sh", 0, f"Piri {NEW} is ready.")
    print(f"ok: {system}: in {time.monotonic() - began:.0f} s")
    li.check(m.package("piri-tui") == NEW, m.package("piri-tui"))
    m.ok("a container", "docker run --rm mirror.gcr.io/library/busybox echo in-42", 0, "in-42")
    m.ok("Compose and buildx", "docker compose version && docker buildx version")
    m.ok("its version", "piri --version", 0, NEW)
    tui = li.Tui(None, dict(os.environ), argv=m.argv(m.who, "piri", "tui", tty=True))
    tui.until("● running", 60); tui.leave(); print(f"ok: {system}: piri tui")
    m.ok("again: nothing to do", f"{m.get} {LINE} | sh", 0, "is installed already")
    m.ok("update check", "piri update --check; true"); print(m.sh("piri update --check")[1])
    m.stop()
m = machine("debian:12", "update")
file = f"piri-lite_{li.OLD}_{li.DEB_ARCH}.deb"
m.ok("piri-lite 0.6.5", f"cd /var/tmp && {m.get} {li.OLD_RELEASE}/{file} > {file} && apt-get install -y ./{file} && kiri host-access tester", user="root")
print(m.sh("piri update --check || kiri update --check")[1])
m.ok("the line for scripts updates it", f"cd /tmp && curl -fsSLO {LINE} && sh install.sh --yes", 0, f"Piri {NEW} is ready.")
li.check(m.package("piri-lite") == NEW, m.package("piri-lite")); m.stop()
print("PASS")
