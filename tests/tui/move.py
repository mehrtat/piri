#!/usr/bin/env python3
"""Drives `piri tui` on a server whose Docker Engine has running containers, as
a person does over SSH: it is asked about them on arrival, moves a Compose
project to Piri, and leaves in the middle of another move, which goes on.
Docker's own CLI says what runs where.

    python3 tests/tui/move.py ssh -tt USER@localhost kiri tui

It makes and removes the containers and the volumes named below, in both
engines. For a CI runner, where both run."""

import os
import subprocess
import sys
import time

from smoke import Tui, check, fail

WEB, DB, CUT = "mv-tui-web", "mv-tui-db", "mv-tui-cut"
VOLUME, CUT_VOLUME = "mv-tui-data", "mv-tui-cut-data"
DOCKER, PIRI = "unix:///var/run/docker.sock", "unix:///run/kiri/docker.sock"
REGISTRIES = [os.environ.get("KIRI_TEST_REGISTRY") or "public.ecr.aws/docker/library", "mirror.gcr.io/library"]


def docker(host, *args):
    out = subprocess.run(["sudo", "docker", "--host", host, *args], capture_output=True, text=True)
    return out.returncode, (out.stdout + out.stderr).strip()


def state(host, name):
    code, out = docker(host, "inspect", "-f", "{{.State.Status}}", name)
    return out if code == 0 else "absent"


def clean():
    for host in (DOCKER, PIRI):
        docker(host, "rm", "-fv", WEB, DB, CUT)
        docker(host, "volume", "rm", "-f", VOLUME, CUT_VOLUME)


def wait(tui, what, is_so, seconds=90):
    end = time.monotonic() + seconds
    while not is_so():
        if time.monotonic() > end:
            fail(f"{what}: not so after {seconds} s:\n{tui.screen.text() if tui else ''}")
        if tui:
            tui.pump(0.5)
        else:
            time.sleep(0.5)
    print(f"ok: {what}", flush=True)


def flat(screen):
    """The words, without the frames and the line ends between them."""
    return " ".join(screen.replace("│", " ").split())


def pick(tui, name):
    """Filters the list, so the row is the first."""
    tui.keys("/")
    tui.pump(0.3)
    tui.keys(name + "\r")
    tui.pump(1)


def main():
    if os.environ.get("GITHUB_ACTIONS") != "true":
        fail("for a CI runner: it runs, stops and removes things on this machine's engines")
    clean()
    for registry in REGISTRIES:
        image = f"{registry}/alpine:3.22"
        code, out = docker(DOCKER, "pull", "-q", image)
        if code == 0:
            break
    check(code == 0, f"pull: {out}")
    project = ("--label", "com.docker.compose.project=mvtui")
    keep = "mkdir -p /data; echo kept >> /data/f; exec sleep 6000"
    # Only in Docker: what is read in Piri is the copy, not a file being
    # written anew.
    fill = "[ -e /d/end ] || { dd if=/dev/zero of=/d/big bs=1M count=300 2>/dev/null; echo whole > /d/end; }; exec sleep 6000"
    for name, extra, script in (
        (DB, (*project, "-v", f"{VOLUME}:/data"), keep),
        (WEB, project, keep),
        (CUT, ("-v", f"{CUT_VOLUME}:/d"), fill),
    ):
        code, out = docker(DOCKER, "run", "-d", "--stop-timeout", "1", "--name", name, *extra, image, "sh", "-c", script)
        check(code == 0, out)
    wait(None, "Docker runs three containers", lambda: docker(DOCKER, "exec", CUT, "cat", "/d/end")[1] == "whole")

    env = {k: os.environ[k] for k in ("HOME", "PATH", "USER") if k in os.environ}
    env.update(TERM="xterm-256color", LANG="C.UTF-8")
    tui = Tui(None, env, argv=sys.argv[1:])
    screen = tui.until("Docker Engine runs here too", 60)
    check("that Piri does not" in flat(screen) and "y yes" in screen, screen)
    print(screen)
    print("ok: who arrives is asked about Docker's containers", flush=True)
    tui.keys("n")
    tui.pump(1)
    screen = tui.until("M opens it")
    check("Docker Engine has" in screen and "not in Piri yet" in flat(screen), screen)
    print("ok: after a no the message stays, over the list of containers", flush=True)
    check(state(DOCKER, WEB) == "running", "looking stopped it")

    tui.keys("M")
    tui.until("╭─ From Docker Engine", 30)
    pick(tui, WEB)
    print(tui.until("running in Docker", 30))
    tui.keys("m")
    screen = tui.until("y yes")
    check("2 containers go from Docker Engine to Piri" in flat(screen) and DB in flat(screen), screen)
    print(screen)
    check(state(DOCKER, WEB) == "running", "stopped before the yes")
    tui.keys("y")
    wait(tui, "the chosen one and the rest of its project run in Piri", lambda: (state(PIRI, WEB), state(PIRI, DB)) == ("running", "running"))
    tui.until("2 moved to Piri", 60)
    check((state(DOCKER, WEB), state(DOCKER, DB)) == ("exited", "exited"), "still running in Docker")
    lines = docker(PIRI, "exec", DB, "cat", "/data/f")[1].split()
    check(lines == ["kept", "kept"], f"the volume: {lines}")
    print("ok: with the files of its volume", flush=True)
    tui.keys("\x1b")
    tui.pump(1)

    # The connection drops while the next one is stopped in Docker.
    pick(tui, CUT)
    tui.until("running in Docker", 30)
    tui.keys("m")
    tui.until("y yes")
    tui.keys("y")
    wait(tui, "the next one is stopped in Docker", lambda: state(DOCKER, CUT) == "exited")
    tui.process.kill()
    wait(None, "it runs in Piri though the connection dropped", lambda: state(PIRI, CUT) == "running")
    size = docker(PIRI, "exec", CUT, "sh", "-c", "stat -c %s /d/big; cat /d/end")[1].split()
    check(size == ["314572800", "whole"], f"its volume: {size}")

    # Back again: no second question, and the list tells how it went.
    tui = Tui(None, env, argv=sys.argv[1:])
    tui.until("● running", 30)
    tui.pump(5)
    check("y yes" not in tui.screen.text(), f"asked again:\n{tui.screen.text()}")
    tui.keys(":import\r")
    tui.until("╭─ From Docker Engine", 30)
    pick(tui, CUT)
    print(tui.until("in Piri", 30))
    print("ok: the next visit is not asked again, and sees it in Piri", flush=True)
    tui.leave()
    clean()
    print("PASS")


if __name__ == "__main__":
    main()
