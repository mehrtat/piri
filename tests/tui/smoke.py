#!/usr/bin/env python3
"""Drives `piri tui` in a real pseudo-terminal against fake_engine.py: it shows
containers, opens logs, hands the terminal to a shell and takes it back, stays
quiet while idle, and leaves the terminal as it found it.

    python3 tests/tui/smoke.py target/debug/kiri

Nothing outside a temporary directory is read or written, and only the fake
engine is spoken to (HOME, KIRI_SOCKET, DOCKER_HOST and PATH are all set), but
for Updates, which asks GitHub for the latest release where there is a network."""

import codecs
import fcntl
import json
import os
import pty
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import time

from fake_engine import Engine

CSI = re.compile(r"\x1b\[([0-9;?<>=]*)([ -/]*[@-~])")


class Screen:
    """Just enough of a terminal to read back what ratatui draws."""

    def __init__(self, rows, cols):
        self.resize(rows, cols)
        self.pending = ""

    def resize(self, rows, cols):
        self.rows, self.cols = rows, cols
        self.cells = [[" "] * cols for _ in range(rows)]
        self.x = self.y = 0

    def feed(self, text):
        data = self.pending + text
        self.pending = ""
        i = 0
        while i < len(data):
            c = data[i]
            if c == "\x1b":
                m = CSI.match(data, i)
                if m:
                    self._csi(m.group(1), m.group(2))
                    i = m.end()
                    continue
                # Cut in two by the read: wait for the rest.
                if len(data) - i < 64:
                    self.pending = data[i:]
                    return
                i += 2
                continue
            if c == "\r":
                self.x = 0
            elif c == "\n":
                self.y = min(self.y + 1, self.rows - 1)
            elif c >= " ":
                if self.x < self.cols and self.y < self.rows:
                    self.cells[self.y][self.x] = c
                self.x += 1
            i += 1

    def _csi(self, params, final):
        if params.startswith(("?", ">", "<", "=")):
            if params == "?1049" and final in "hl":
                self.resize(self.rows, self.cols)
            return
        nums = [int(n) if n else 0 for n in params.split(";")] if params else []
        if final == "H":
            self.y = max((nums[0] if nums else 1) - 1, 0)
            self.x = max((nums[1] if len(nums) > 1 else 1) - 1, 0)
        elif final == "J" and nums[:1] == [2]:
            self.cells = [[" "] * self.cols for _ in range(self.rows)]

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.cells)


class Tui:
    def __init__(self, binary, env, rows=30, cols=120, argv=None):
        self.master, self.slave = pty.openpty()
        self.screen = Screen(rows, cols)
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self.raw = b""
        self._size(rows, cols)
        self.before = termios.tcgetattr(self.slave)

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        self.process = subprocess.Popen(
            argv or [binary, "tui"], stdin=self.slave, stdout=self.slave, stderr=self.slave, env=env, preexec_fn=controlling_terminal
        )

    def _size(self, rows, cols):
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def resize(self, rows, cols):
        self.screen.resize(rows, cols)
        self._size(rows, cols)
        os.killpg(self.process.pid, signal.SIGWINCH)
        # crossterm 0.29 holds a key back until the next one when it comes in
        # the same wake-up as the resize (event/source/unix/mio.rs returns at
        # the signal, and epoll does not report the key again).
        self.pump(0.3)

    def pump(self, seconds):
        """Reads what arrives for `seconds`; how many bytes came."""
        end = time.monotonic() + seconds
        got = 0
        while True:
            left = end - time.monotonic()
            if left <= 0:
                return got
            if select.select([self.master], [], [], left)[0]:
                try:
                    data = os.read(self.master, 65536)
                except OSError:
                    return got
                if not data:
                    return got
                got += len(data)
                self.raw += data
                self.screen.feed(self.decoder.decode(data))

    def until(self, what, timeout=15.0):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self.pump(0.1)
            if what in self.screen.text():
                return self.screen.text()
            if self.process.poll() is not None:
                break
        fail(f"never saw {what!r} (exit {self.process.poll()}):\n{self.screen.text()}\n--- raw tail: {self.raw[-600:]!r}")

    def keys(self, data):
        os.write(self.master, data.encode() if isinstance(data, str) else data)

    def leave(self):
        """q asks first; y is the yes."""
        self.keys("q")
        self.until("Quit?")
        check(self.process.poll() is None, "q quit without asking")
        self.keys("y")
        self.finish()

    def finish(self, expect=0):
        end = time.monotonic() + 10
        while self.process.poll() is None and time.monotonic() < end:
            self.pump(0.1)
        if self.process.poll() is None:
            self.process.kill()
            fail("did not exit")
        self.pump(0.3)
        check(self.process.returncode == expect, f"exit status {self.process.returncode}")
        left = self.raw.rfind(b"\x1b[?1049l")
        check(left > self.raw.rfind(b"\x1b[?1049h"), "the alternate screen was not left")
        check(self.raw.rfind(b"\x1b[?25h") > self.raw.rfind(b"\x1b[?25l"), "the cursor was not shown again")
        after = termios.tcgetattr(self.slave)
        check(after[:4] == self.before[:4], f"terminal modes not restored: {self.before[:4]} -> {after[:4]}")
        os.close(self.master)
        os.close(self.slave)


def fail(message):
    print(f"FAIL: {message}", file=sys.stderr)
    sys.exit(1)


def check(ok, message):
    if not ok:
        fail(message)


# The docker CLI as the importer calls it, for a Docker with two containers.
FAKE_DOCKER = r"""#!/bin/sh
echo "$DOCKER_HOST $*" >> "$HOME/docker-calls"
case "$*" in
  *"--context kiri"*) ;;
  *" ps -a "*)
    echo '{"ID":"d1","Names":"legacy-db","Image":"postgres:16","State":"running","Labels":""}'
    echo '{"ID":"d2","Names":"legacy-web","Image":"nginx:1.27","State":"running","Labels":""}' ;;
  *'{"id":'*) echo '{"id":"d1ff","image":"postgres:16"}'; echo '{"id":"d2ff","image":"nginx:1.27"}' ;;
  *" container inspect "*)
    echo '{"Id":"d1ff","Name":"/legacy-db","State":{"Running":true},"Config":{"Image":"postgres:16","Labels":{"com.docker.compose.project":"legacy"}},"HostConfig":{"NetworkMode":"legacy_default"},"Mounts":[{"Type":"volume","Name":"legacy_pg","Destination":"/d"}]}'
    echo '{"Id":"d2ff","Name":"/legacy-web","State":{"Running":true},"Config":{"Image":"nginx:1.27","Labels":{"com.docker.compose.project":"legacy"}},"HostConfig":{"NetworkMode":"legacy_default","PortBindings":{"80/tcp":[{"HostPort":"8081"}]}},"Mounts":[]}' ;;
  *" image ls "*) echo '{"Repository":"postgres","Tag":"16","Digest":"<none>","Size":"430MB"}' ;;
  *" volume ls "*) echo '{"Name":"legacy_pg"}' ;;
esac
"""


def main():
    if len(sys.argv) != 2:
        fail("usage: smoke.py PATH-TO-kiri")
    binary = os.path.abspath(sys.argv[1])
    work = tempfile.mkdtemp(prefix="piri-tui-")
    bindir = os.path.join(work, "bin")
    os.makedirs(bindir)
    os.symlink("/bin/sh", os.path.join(bindir, "sh"))
    sock = os.path.join(work, "run", "docker.sock")
    env = {
        "HOME": work, "KIRI_SOCKET": sock, "DOCKER_HOST": "unix://" + sock, "PATH": bindir,
        "TERM": "xterm-256color", "LANG": "C.UTF-8", "XDG_RUNTIME_DIR": work,
        # Not this machine's own Docker.
        "PIRI_DOCKER_SOCKET": os.path.join(work, "no-docker.sock"),
    }
    # Signed in to Share, with a stand-in for its server that only counts who
    # calls: quitting must not touch the account's other tunnels.
    share = socket.create_server(("127.0.0.1", 0))
    share.setblocking(False)
    env["KIRI_SHARE_CONFIG"] = os.path.join(work, "share.json")
    env["KIRI_SHARE_CONNECT"] = "127.0.0.1:%d" % share.getsockname()[1]
    with open(env["KIRI_SHARE_CONFIG"], "w") as f:
        json.dump({"server": "edge.invalid", "token": "fake", "login": "me", "device": "fake"}, f)
    os.chmod(env["KIRI_SHARE_CONFIG"], 0o600)
    engine = Engine(sock)
    try:
        tui = Tui(binary, env)
        tui.until("nightly-job")
        screen = tui.until("0.6.5-test")
        for word in ("web", "db", "shop", "nginx:alpine", "running"):
            check(word in screen, f"no {word!r}:\n{screen}")
        print("ok: containers listed")

        # db sorts first in its project; the row below it is web.
        tui.keys("j")
        tui.keys("l")
        screen = tui.until("hello from web")
        tui.until("slow request")
        check("title" not in tui.screen.text(), "an escape sequence got through")
        print("ok: logs shown, their escape sequences dropped")

        tui.keys("\x1b")
        time.sleep(0.2)
        tui.keys("e")
        tui.until("FAKE-SHELL$")
        tui.keys("exit\r")
        tui.until("nightly-job")
        print("ok: shell handed the terminal over and back")

        tui.resize(24, 80)
        screen = tui.until("nightly-job")
        check("WORKLOADS" in screen and len(screen.split("\n")) <= 24, screen)
        print("ok: redrawn at 80x24")

        # A right click, as a terminal sends it, and a click on a line.
        def click(button, what):
            lines = tui.screen.text().split("\n")
            row = next(i for i, line in enumerate(lines) if what in line)
            tui.keys(f"\x1b[<{button};{lines[row].index(what) + 1};{row + 1}M\x1b[<{button};{lines[row].index(what) + 1};{row + 1}m")
        click(2, "nightly-job")
        tui.until("Copy ID")
        click(0, "Remove")
        tui.until("y yes")
        click(0, "Esc no")
        tui.pump(0.5)
        check("y yes" not in tui.screen.text(), tui.screen.text())
        print("ok: a right click opens the menu, Remove asks, and no keeps it")

        tui.pump(6)
        idle = tui.pump(6)
        check(idle <= 60, f"{idle} bytes in 6 idle seconds")
        print(f"ok: idle for 6 s wrote {idle} bytes")

        tui.leave()
        print("ok: q asks, y quits, and the terminal is restored")

        for sig in (signal.SIGTERM, signal.SIGHUP):
            tui = Tui(binary, env)
            tui.until("nightly-job")
            tui.process.send_signal(sig)
            tui.finish()
            print(f"ok: {sig.name} restores the terminal")

        check(not select.select([share], [], [], 0)[0], "the Share server was called without the Share screen being opened")
        print("ok: quitting leaves the account's other tunnels alone")

        writes = sorted({(m, t.split("?")[0]) for m, t in engine.requests if m != "GET"})
        check(all(t.startswith("/exec/") or t.endswith("/exec") for _, t in writes), f"looking changed something: {writes}")
        print(f"ok: the only writes to the engine were the shell's: {len(writes)}")

        env["KIRI_SOCKET"] = os.path.join(work, "nobody", "docker.sock")
        tui = Tui(binary, env)
        screen = tui.until("No engine answers")
        check("systemctl enable --now kiri" in screen, screen)
        tui.leave()
        print("ok: without an engine the setup screen explains")

        # Every screen opens and draws with whatever the engine answers, at the
        # smallest size, and opening one changes nothing.
        env["KIRI_SOCKET"] = sock
        for name in ("KIRI_SHARE_CONFIG", "KIRI_SHARE_CONNECT"):
            del env[name]
        engine.requests.clear()
        tui = Tui(binary, env)
        tui.until("nightly-job")
        tui.resize(24, 80)
        titles = ["Images", "Volumes", "Networks", "Compose", "Builds", "Kubernetes", "Share", "Machines", "Registries",
                  "From Docker", "Plugins", "GPU", "Storage", "MCP", "Settings", "Diagnostics", "Updates", "Setup"]
        for title in titles:
            tui.keys("]")
            tui.until("╭─ " + title)
            tui.pump(0.5)
            check(tui.process.poll() is None, f"{title} ended the program")
        # Builds lists with `docker buildx`, whose probe of /grpc the engine
        # answers without waking a builder.
        probes = {("HEAD", "/_ping"), ("POST", "/grpc")}
        writes = sorted({(m, t) for m, t in engine.requests if m != "GET"} - probes)
        check(not writes, f"opening a screen changed something: {writes}")
        tui.leave()
        print(f"ok: {len(titles)} more screens open at 80x24 and change nothing")

        # A server whose Docker Engine has containers: who arrives is asked
        # once, and the message stays until told not to.
        with open(os.path.join(bindir, "docker"), "w") as f:
            f.write(FAKE_DOCKER)
        os.chmod(os.path.join(bindir, "docker"), 0o755)
        env["PIRI_DOCKER_SOCKET"] = os.path.join(work, "docker", "docker.sock")
        other = Engine(env["PIRI_DOCKER_SOCKET"], {"Version": "28.5.0", "ApiVersion": "1.51"})
        try:
            engine.requests.clear()
            tui = Tui(binary, env)
            screen = tui.until("Docker Engine runs here too")
            check("2 containers (2 running)" in screen and "legacy-db" in screen, screen)
            tui.keys("n")
            tui.pump(0.5)
            screen = tui.until("M opens it")
            check("2 containers (2 running)" in screen and "nightly-job" in screen, screen)
            tui.leave()
            print("ok: with a Docker Engine beside it, it asks about its containers and then keeps a message")
            tui = Tui(binary, env)
            tui.until("M opens it")
            tui.pump(1)
            check("y yes" not in tui.screen.text(), f"asked twice:\n{tui.screen.text()}")
            tui.keys("M")
            screen = tui.until("running in Docker")
            check("Goes with" in screen and "8081" in screen, screen)
            tui.keys("\r")
            tui.until("Move to Piri")
            tui.keys("\r")
            screen = tui.until("y yes")
            check("2 containers go from Docker" in screen, screen)
            tui.keys("\x1b")
            tui.pump(0.5)
            tui.keys("n")
            tui.pump(0.5)
            tui.keys("[")
            tui.until("╭─ Registries")
            check("M opens it" not in tui.screen.text(), tui.screen.text())
            tui.leave()
            with open(os.path.join(work, "docker-calls")) as f:
                calls = f.read()
            check(not re.search(r" (stop|start|run|rm|create|cp|pull|load|update) ", calls), calls)
            check(all(line.startswith("unix://" + env["PIRI_DOCKER_SOCKET"]) for line in calls.splitlines()), calls)
            writes = {(m, t) for m, t in engine.requests + other.requests if m not in ("GET", "HEAD")} - probes
            check(not writes, f"looking changed something: {writes}")
            print("ok: M opens the list, a move asks first, n ends the message, and nothing was changed")
        finally:
            other.close()

        out = subprocess.run([binary, "tui"], stdin=subprocess.DEVNULL, capture_output=True, env=env, timeout=10)
        check(out.returncode != 0 and b"ssh -t" in out.stderr, f"without a terminal: {out.returncode} {out.stderr!r}")
        print("ok: without a terminal it says so")
    finally:
        share.close()
        engine.close()
        shutil.rmtree(work, ignore_errors=True)
    print("PASS")


if __name__ == "__main__":
    main()
