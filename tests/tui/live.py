#!/usr/bin/env python3
"""Drives `piri tui` on a real engine, as a person does over SSH: runs an image
through the form, reads its log, opens a shell in it, stops and removes it and
its volume. Docker's own CLI says whether each really happened. It also prints
what an idle session costs.

    python3 tests/tui/live.py ssh -tt USER@localhost kiri tui

It makes and removes one container and one volume, named below, and pulls
alpine. The engine is the docker context `kiri` of root. For a CI runner."""

import os
import subprocess
import sys
import time

from smoke import Tui, check, fail

NAME = "piri-tui-live"
VOLUME = "piri-tui-live-data"
# The second is asked when the first answers "too many requests" (429), as it
# does to a runner whose address has pulled a lot: that is not the UI failing.
REGISTRIES = [os.environ.get("KIRI_TEST_REGISTRY") or "public.ecr.aws/docker/library", "mirror.gcr.io/library"]


def docker(*args):
    out = subprocess.run(["sudo", "docker", "--context", "kiri", *args], capture_output=True, text=True)
    return out.returncode, (out.stdout + out.stderr).strip()


def state():
    code, out = docker("inspect", "-f", "{{.State.Status}}", NAME)
    return out if code == 0 else "gone"


def wait(tui, what, is_so, seconds=40):
    end = time.monotonic() + seconds
    while not is_so():
        if time.monotonic() > end:
            fail(f"{what}: not so after {seconds} s:\n{tui.screen.text()}")
        tui.pump(0.5)
    print(f"ok: {what}", flush=True)


def find(tui, words):
    """Filters the list, so the row is the first."""
    tui.keys("/")
    tui.pump(0.3)
    tui.keys(words + "\r")
    tui.pump(1)


def cost():
    """CPU seconds and memory of the UI, on the server's side."""
    pid = subprocess.run(["pgrep", "-n", "-x", "kiri", "-u", str(os.getuid())], capture_output=True, text=True).stdout.strip()
    check(pid, "no process of the UI")
    with open(f"/proc/{pid}/stat") as f:
        fields = f.read().rsplit(")", 1)[1].split()
    with open(f"/proc/{pid}/status") as f:
        rss = next(int(line.split()[1]) for line in f if line.startswith("VmRSS"))
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK"), rss / 1024


def main():
    if os.environ.get("GITHUB_ACTIONS") != "true":
        fail("for a CI runner: it runs and removes things on this machine's engine")
    for registry in REGISTRIES:
        code, out = docker("pull", "-q", f"{registry}/alpine:latest")
        if code == 0 or "429" not in out:
            break
    check(code == 0, f"pull: {out}")

    env = {k: os.environ[k] for k in ("HOME", "PATH", "USER") if k in os.environ}
    env.update(TERM="xterm-256color", LANG="C.UTF-8")
    began = time.monotonic()
    tui = Tui(None, env, argv=sys.argv[1:])
    tui.until("╭─ Containers", 30)
    tui.until("● running", 30)
    print(f"ok: up over SSH in {time.monotonic() - began:.1f} s", flush=True)

    tui.keys("]")
    tui.until("╭─ Images")
    find(tui, "alpine")
    tui.keys("R")
    tui.until("Restart:")
    # Name, ports, volumes, environment, command; the last keeps the form's "no".
    for value in (NAME, "", f"{VOLUME}:/data", "TUI_SECRET=hush", "sh -c 'echo live-line; exec sleep 600'", ""):
        tui.keys(value + "\r")
        tui.pump(0.3)
    wait(tui, "the form ran the container", lambda: state() == "running")
    mounts = docker("inspect", "-f", "{{range .Mounts}}{{.Name}}{{end}}", NAME)[1]
    check(mounts == VOLUME, f"mounts: {mounts}")

    tui.keys("[")
    tui.until("╭─ Containers")
    find(tui, NAME)
    tui.until(NAME)
    tui.keys("l")
    tui.until("live-line")
    print("ok: its log is shown", flush=True)
    tui.keys("\x1b")
    tui.pump(1)

    tui.keys("e")
    tui.until("/ #", 20)
    tui.keys("echo in-$((40+2)) >/data/proof; cat /data/proof\r")
    tui.until("in-42")
    tui.keys("exit\r")
    tui.until("╭─ Containers", 20)
    print("ok: a shell in it", flush=True)

    tui.pump(5)
    before, _ = cost()
    sent = tui.pump(20)
    after, rss = cost()
    print(f"ok: idle beside a running container for 20 s: {sent} bytes, {(after - before) / 20 * 100:.2f}% of a CPU, {rss:.0f} MB", flush=True)
    check(sent < 20000, f"{sent} bytes in 20 idle seconds")

    tui.keys("S")
    wait(tui, "S stopped it", lambda: state() == "exited")
    tui.pump(1.5)
    # Enter opens the row's menu; Remove is its last line.
    tui.keys("\r")
    tui.until("Copy ID")
    tui.keys("\x1b[A\r")
    tui.until("y yes")
    check(state() == "exited", "removed before the yes")
    tui.keys("y")
    wait(tui, "Remove in its menu and y removed it", lambda: state() == "gone")

    for title in ("Images", "Volumes"):
        tui.keys("]")
        tui.until("╭─ " + title)
    find(tui, VOLUME)
    tui.keys("d")
    tui.until("y yes")
    tui.keys("n")
    tui.pump(1)
    check(docker("volume", "inspect", VOLUME)[0] == 0, "n removed the volume")
    tui.keys("d")
    tui.until("y yes")
    tui.keys("y")
    wait(tui, "the volume stayed on n and went on y", lambda: docker("volume", "inspect", VOLUME)[0] != 0)

    tui.leave()
    print("PASS")


if __name__ == "__main__":
    main()
