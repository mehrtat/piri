#!/usr/bin/env python3
"""Runs packaging/linux/install.sh the way its readers do, `curl … | sh`, on
the systems it is for, each a privileged container whose first process is
systemd: once where there is no Piri, once over an older piri-lite, once over a
kiri from before the rebrand, and once as `piri update`. Arch Linux, whose
package is built from a PKGBUILD first, is only updated.

    python3 tests/linux-install.py DIR [SYSTEM ...]
    python3 tests/linux-install.py DIR here

DIR has what a release has: the packages, SHA256SUMS-linux and install.sh.
SYSTEM is one of SYSTEMS below, such as debian:12; without one all of them run,
side by side. For a CI runner with Docker, never a machine whose engine is in
use: the containers are privileged. `here` is the machine it runs on itself, as
root: a WSL 2 distribution on a runner, whose kernel no container has."""

import glob
import json
import multiprocessing
import os
import platform
import re
import subprocess
import sys
import tempfile
import time
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "tui"))
from smoke import Tui, check, fail  # noqa: E402

OLD = "0.6.5"
OLD_RELEASE = f"https://github.com/mehrtat/piri/releases/download/v{OLD}"
# The last one with the old names.
KIRI = "0.6.3"
NETWORK = "piri-install"
# Not Docker's own range, which Piri's networks inside may take as well.
SUBNET, HOST = "10.231.0.0/24", "10.231.0.1"
# The second is asked when the first says no, as with "too many requests".
REGISTRIES = ("public.ecr.aws/docker/library", "mirror.gcr.io/library")

USER = "useradd -m tester && echo 'tester ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/tester"
APT = "apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends systemd systemd-sysv dbus ca-certificates python3"
# What the image lacks to be a server, who installs Piri there, and with what.
SYSTEMS = {
    "debian:12": (f"{APT} sudo curl", "tester", "curl -fsSL"),
    "ubuntu:24.04": (f"{APT} sudo wget", "tester", "wget -qO-"),
    "fedora:43": ("dnf install -y -q systemd sudo", "tester", "curl -fsSL"),
    "almalinux:9": ("dnf install -y -q systemd", "root", "curl -fsSL"),
    "opensuse/leap:15.6": ("zypper -nq install systemd shadow sudo curl", "tester", "curl -fsSL"),
}
# An image of its own, for x86-64 only; the PKGBUILD in that release's tree is
# the one of the release before it, 0.6.5.
ARCH = "archlinux:base-devel"
SYSTEMS[ARCH] = ("true", "tester", "curl -fsSL")
PKGBUILD, PKGBUILD_MAKES = "https://raw.githubusercontent.com/mehrtat/piri/v0.7.0/contrib/linux/arch/PKGBUILD", "0.6.5"
DEB_ARCH = {"x86_64": "amd64", "aarch64": "arm64"}[platform.machine()]


def run(*argv, **more):
    out = subprocess.run(argv, capture_output=True, text=True, **more)
    return out.returncode, out.stdout + out.stderr


def docker(*args, **more):
    return run("docker", *args, **more)


class Machine:
    def __init__(self, system, kind):
        self.system, self.kind = system, kind
        self.setup, self.who, self.get = SYSTEMS[system]
        self.deb = system.startswith(("debian", "ubuntu"))
        self.image = "piri-install-" + re.sub(r"[^a-z0-9]+", "-", system)
        self.name = f"{self.image}-{kind}"

    def build(self):
        froms = ("ghcr.io/archlinux",) if self.system == ARCH else ("registry.opensuse.org", "mirror.gcr.io") if "/" in self.system else REGISTRIES
        user = USER if self.who == "tester" else "true"
        for place in froms * 2:
            try:
                code, out = docker("build", "-t", self.image, "-", input=f"FROM {place}/{self.system}\nRUN {self.setup}\nRUN {user}\n", timeout=420)
            except subprocess.TimeoutExpired:
                # The system's own package mirror hangs now and then; the next
                # try gets another one.
                code, out = 1, f"{place}: not built after 420 s"
                print(f"{self.system}: {out}", flush=True)
            if code == 0:
                return
        fail(f"{self.system}: no image:\n{out[-3000:]}")

    def start(self):
        docker("rm", "-fv", self.name)
        code, out = docker(
            "run", "-d", "--name", self.name, "--network", NETWORK, "--privileged", "--cgroupns=private", "--tmpfs", "/run", "--tmpfs", "/tmp",
            "-v", "/var/lib/kiri", "-e", "container=docker", self.image, "/usr/lib/systemd/systemd",
        )
        check(code == 0, f"{self.name}: {out}")

    def stop(self):
        docker("rm", "-fv", self.name)

    def boot(self):
        self.start()
        end = time.monotonic() + 90
        while self.sh("systemctl is-system-running", "root")[1].strip() not in ("running", "degraded"):
            check(time.monotonic() < end, f"{self.name}: systemd did not start:\n{docker('logs', self.name)[1][-2000:]}")
            time.sleep(0.5)

    def env(self, user):
        # The PATH of a login: a user's has no sbin on Debian.
        path = "/usr/local/bin:/usr/bin:/bin" if user != "root" else "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
        return [f"PATH={path}", "TERM=xterm-256color", "LANG=C.UTF-8"]

    def argv(self, user, *command, tty=False):
        """What runs `command` on the machine, as `user`."""
        env = [part for e in self.env(user) for part in ("-e", e)]
        return ["docker", "exec", *(["-it"] if tty else []), "-u", user, *env, self.name, *command]

    def sh(self, command, user=None):
        return run(*self.argv(user or self.who, "sh", "-c", command), timeout=900)

    def said(self, what, got, out, code, says):
        check(got == code and says in out, f"{self.name}: {what}: exit {got} (wanted {code}, and {says!r}):\n{out}")
        print(f"ok: {self.system}: {what}", flush=True)

    def ok(self, what, command, code=0, says="", user=None):
        got, out = self.sh(command, user)
        self.said(what, got, out, code, says)
        return out

    def install(self, release, options=""):
        return f"{self.get} {self.url}/install.sh | PIRI_RELEASE_URL={release} sh{' -s -- ' + options if options else ''}"

    def answer(self, what, key, code, says, command=None):
        """The same line in a terminal, where it asks."""
        tui = Tui(None, dict(os.environ), argv=self.argv(self.who, "sh", "-c", command or self.install(self.url), tty=True))
        tui.until("Go on? [y/N]", 120)
        tui.keys(key + "\r")
        end = time.monotonic() + 300
        while tui.process.poll() is None and time.monotonic() < end:
            tui.pump(0.2)
        tui.pump(0.3)
        self.said(what, tui.process.poll(), tui.raw.decode(errors="replace"), code, says)

    def pid(self):
        return self.sh("systemctl show -p MainPID --value kiri", "root")[1].strip()

    def package(self, name):
        if self.system == ARCH:
            return self.sh(f"pacman -Q {name} | sed 's/.* //; s/-[^-]*$//'", "root")[1].strip()
        query = "dpkg-query -W -f '${Version}'" if self.deb else "rpm -q --qf '%{VERSION}'"
        return self.sh(f"{query} {name}", "root")[1].strip()


class Here(Machine):
    def __init__(self):
        self.system = self.name = "here"
        self.who, self.get, self.deb = "tester", "curl -fsSL", os.path.exists("/etc/debian_version")

    def start(self):
        code, out = run("sh", "-c", USER)
        check(code == 0, out)

    def stop(self):
        pass

    def argv(self, user, *command, tty=False):
        return ["setpriv", f"--reuid={user}", f"--regid={user}", "--init-groups", "--reset-env", "env", *self.env(user), *command]


def fresh(m, new):
    m.ok("a file that is not the one the release lists is refused", m.install(m.url + "/bad"), 1, "its SHA-256 differs")
    m.ok("so is a release that has no piri-tui", m.install(OLD_RELEASE), 1, "has no piri-tui package")
    m.ok("neither left anything", "! command -v piri && ! command -v kiri && ! ls -d /tmp/tmp.*", user="root")
    desktop = "ldconfig -p | grep -iE 'libgtk|webkit' || true"
    had = m.sh(desktop, "root")[1]
    began = time.monotonic()
    out = m.ok("one line installs it", m.install(m.url), 0, f"Piri {new} is ready.")
    print(f"ok: {m.system}: in {time.monotonic() - began:.0f} s", flush=True)
    check(m.package("piri-tui") == new, f"{m.name}: piri-tui is {m.package('piri-tui')!r}")
    m.ok("the engine runs, now and at every boot", "systemctl is-active kiri && systemctl is-enabled kiri")
    m.ok("no window came with it", "! [ -e /usr/lib/kiri/kiri-window ]", user="root")
    check(m.sh(desktop, "root")[1] == had, f"{m.name}: GTK or WebKitGTK came with it")
    hello = " || ".join(f"docker run --rm {place}/busybox sh -c 'echo in-$((40+2))'" for place in REGISTRIES)
    m.ok("its docker runs a container", hello, 0, "in-42")
    m.ok("with Compose and buildx", "docker compose version && docker buildx version")

    tui = Tui(None, dict(os.environ), argv=m.argv(m.who, "piri", "tui", tty=True))
    tui.until("╭─ Containers", 40)
    tui.until("● running", 40)
    tui.leave()
    print(f"ok: {m.system}: piri tui opens on it, and quits", flush=True)

    before = m.pid()
    m.ok("run again, it finds nothing to do", m.install(m.url), 0, "is installed already")
    check(m.pid() == before, f"{m.name}: running it again restarted the engine")

    # As Piri for Windows does to a WSL 2 distribution.
    other = "systemctl stop kiri && systemd-run -q --unit other -E HOME=/var/lib/kiri-daemon -E KIRI_SOCKET=/run/other.sock /usr/bin/kiri daemon"
    m.ok("another engine starts", f"{other} && timeout 30 sh -c \"until grep -q '0100007F:B91F 00000000:0000 0A' /proc/net/tcp; do sleep 0.2; done\"", user="root")
    m.ok("beside another engine it says so", m.install(m.url), 1, "another Piri engine is running on this machine")
    m.ok("that one stops", "systemctl stop other", user="root")
    m.ok("and then the engine is started again", m.install(m.url), 0, f"Piri {new} is ready.")

    m.ok("the line it gives to remove it works", "yes | " + re.search(r"Remove it: +(.+)", out).group(1))
    m.ok("and its data stays", "! command -v piri && ! systemctl is-active kiri && test -d /var/lib/kiri-daemon", user="root")


def older(new):
    """A trial build of a branch is 0.0.0-dev.N, and is not put over a release."""
    return [int(n) for n in re.findall(r"\d+", new)[:3]] < [int(n) for n in OLD.split(".")]


def update(m, new):
    file = f"piri-lite_{OLD}_{DEB_ARCH}.deb" if m.deb else f"piri-lite-{OLD}-1.{platform.machine()}.rpm"
    # openSUSE has shadow, and that rpm asked for shadow-utils.
    tool = "apt-get install -y" if m.deb else "rpm -i --nodeps" if "leap" in m.system else "dnf install -y"
    m.ok(f"piri-lite {OLD} is here", f"cd /var/tmp && {m.get} {OLD_RELEASE}/{file} > {file} && {tool} ./{file} && kiri host-access {m.who}", user="root")
    before = m.pid()
    if older(new):
        m.ok("an older one is not put over it", m.install(m.url, "--yes"), 1, f"Going back to {new} is not possible")
        check(m.pid() == before, f"{m.name}: the engine was restarted")
        return
    m.ok("with no terminal to ask on, it changes nothing", m.install(m.url), 1, "add --yes")
    m.answer("nor after a no", "n", 1, "nothing was changed")
    check((m.package("piri-lite"), m.pid()) == (OLD, before), f"{m.name}: something was changed without a yes")
    m.answer("a yes updates it", "y", 0, f"Piri {new} is ready.")
    check(m.package("piri-lite") == new, f"{m.name}: piri-lite is {m.package('piri-lite')!r}")
    check(m.pid() not in ("", "0", before), f"{m.name}: the engine was not restarted")
    m.ok("it stays piri-lite, and there is no way back", m.install(OLD_RELEASE, "--yes"), 1, f"Going back to {OLD} is not possible")


def rename(m, new):
    """kiri becomes piri, with everything that was in it."""
    file = f"kiri_{KIRI}_{DEB_ARCH}.deb" if m.deb else f"kiri-{KIRI}-1.{platform.machine()}.rpm"
    tool = "apt-get install -y --no-install-recommends" if m.deb else "dnf install -y --setopt=install_weak_deps=False"
    release = f"https://github.com/mehrtat/piri/releases/download/v{KIRI}"
    m.ok(f"kiri {KIRI} is here", f"cd /var/tmp && {m.get} {release}/{file} > {file} && {tool} ./{file} && kiri host-access {m.who}", user="root")
    m.ok("with a volume", "docker volume create kept", 0, "kept")
    out = m.ok("it becomes piri", m.install(m.url, "--yes"), 0, f"Piri {new} is ready.")
    check(m.package("piri") == new, f"{m.name}: piri is {m.package('piri')!r}")
    m.ok("docker is still there, and so is the volume", "docker volume ls -q && docker compose version", 0, "kept\n")
    m.ok("the engine runs, now and at every boot", "systemctl is-active kiri && systemctl is-enabled kiri")
    if not m.deb:
        return
    # What is left of kiri would delete everything on purge.
    away = re.search(r"do not purge the old package kiri:.*\n.*without that: +(.+)", out)
    check(away, f"{m.name}: nothing said about purging kiri:\n{out}")
    m.ok("kiri is cleared away as it says", away.group(1).replace("sudo ", ""), user="root")
    m.ok("piri-tui takes piri's place", f"cd /var/tmp && {m.get} {m.url}/piri-tui_{new}_{DEB_ARCH}.deb > tui.deb && {tool} ./tui.deb", user="root")
    m.ok("piri can be purged then", "dpkg --purge piri", 0, "another Piri package uses them", user="root")
    m.ok("the engine starts again", f"kiri host-access {m.who}", user="root")
    m.ok("and the volume is still there", "docker volume ls -q", 0, "kept\n")
    m.ok("purging the last one deletes the data", "dpkg --purge piri-tui && ! ls -d /var/lib/kiri-daemon && ! ls -A /var/lib/kiri | grep .", user="root")


def piri_update(m, options=""):
    """`piri update`, for which a much newer release is out: these packages."""
    return f"KIRI_UPDATE_URL={m.url}/feed.json PIRI_RELEASE_URL={m.url} piri update {options}"


def itself(m, new):
    """The program updates its own package: this build's, in the place of an older one's."""
    file, deb = f"piri-lite_{OLD}_{DEB_ARCH}.deb", f"piri-lite_{new}_{DEB_ARCH}.deb"
    m.ok(f"piri-lite {OLD} is here", f"cd /var/tmp && {m.get} {OLD_RELEASE}/{file} > {file} && apt-get install -y ./{file} && kiri host-access {m.who}", user="root")
    m.ok("with this build's program", f"cd /var/tmp && {m.get} {m.url}/{deb} > new.deb && dpkg-deb -x new.deb new && install new/usr/bin/kiri /usr/bin/kiri", user="root")
    before = m.pid()
    m.ok("piri update --check only says so", piri_update(m, "--check"), 0, "Run `piri update` to install it.")
    m.ok("piri update has to ask", piri_update(m), 1, "add --yes: piri update --yes")
    check((m.package("piri-lite"), m.pid()) == (OLD, before), f"{m.name}: something was changed without a yes")
    m.ok("a copied binary is not updated", f"cp /usr/bin/kiri /var/tmp/kiri && {piri_update(m).replace('piri update', '/var/tmp/kiri update')}", 0, "of no package")
    m.answer("piri update installs it after a yes", "y", 0, f"Piri {new} is ready.", piri_update(m))
    check(m.package("piri-lite") == new, f"{m.name}: piri-lite is {m.package('piri-lite')!r}")
    check(m.pid() not in ("", "0", before), f"{m.name}: the engine was not restarted")


def arch(m, new):
    m.ok("without piri-bin it names the PKGBUILD", m.install(m.url), 1, "first built from its PKGBUILD")
    made = f"mkdir -p /var/tmp/p && cd /var/tmp/p && {m.get} {PKGBUILD} > PKGBUILD && makepkg --nodeps --noconfirm"
    m.ok(f"piri-bin {PKGBUILD_MAKES} is built", made)
    m.ok("and installed", f"pacman -Sy && pacman -U --noconfirm /var/tmp/p/*.pkg.tar.zst && systemctl daemon-reload && systemd-sysusers && kiri host-access {m.who}", user="root")
    before = m.pid()
    # A login's PATH has docker's folder from there.
    docker_cli = ". /etc/profile.d/kiri.sh && docker"
    m.ok("with a volume", f"{docker_cli} volume create kept", 0, "kept")
    if older(new):
        m.ok("an older one is not put over it", m.install(m.url, "--yes"), 1, "is not possible")
        return
    m.answer("nothing changes after a no", "n", 1, "nothing was changed")
    check((m.package("piri-bin"), m.pid()) == (PKGBUILD_MAKES, before), f"{m.name}: something was changed without a yes")
    m.answer("a yes updates it", "y", 0, f"Piri {new} is ready.")
    check(m.package("piri-bin") == new, f"{m.name}: piri-bin is {m.package('piri-bin')!r}")
    after = m.pid()
    check(after not in ("", "0", before), f"{m.name}: the engine was not restarted")
    m.ok("the new engine answers, and the volume is still there", f"{docker_cli} volume ls -q", 0, "kept\n")
    m.ok("piri update finds the package too", piri_update(m, "--yes"), 0, "is installed already (the package piri-bin)")
    check(m.pid() == after, f"{m.name}: that restarted the engine")


def on(m, test, url, new):
    m.url = url
    try:
        m.boot()
        test(m, new)
    except BaseException:
        # What the engine said.
        print(f"{m.name}: the engine's log:\n{m.sh('systemctl status kiri --no-pager; journalctl -u kiri -n 40 --no-pager', 'root')[1]}", file=sys.stderr, flush=True)
        raise
    finally:
        m.stop()


def one(system, url, new):
    """The machines of a system, one after the other."""
    m = Machine(system, "fresh")
    m.build()
    if system == ARCH:
        on(m, arch, url, new)
        return
    on(m, fresh, url, new)
    on(Machine(system, "update"), update, url, new)
    # The others have no WebKitGTK 4.1 or no shadow-utils, which that kiri's rpm asked for.
    if not older(new) and system in ("debian:12", "ubuntu:24.04", "fedora:43"):
        on(Machine(system, "rename"), rename, url, new)
    if not older(new) and m.deb:
        on(Machine(system, "itself"), itself, url, new)


def cut_off(script):
    """A download that stops anywhere before its last line runs nothing."""
    with open(script, "rb") as f:
        text = f.read()

    def ran(part):
        # Without any command, the first thing it does is to give up.
        out = subprocess.run(["/bin/sh"], input=part, capture_output=True, env={"PATH": "/nonexistent"}, timeout=20)
        return b"piri: this is for Linux" in out.stderr

    check(ran(text), "install.sh ran without a word")
    last = text.rindex(b"main ")
    for n in [*range(0, last, 60), *range(last - 40, last + 4)]:
        check(not ran(text[:n]), f"install.sh ran after {n} of its {len(text)} bytes")
    print("ok: cut short, install.sh runs nothing", flush=True)


class Quiet(SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


def main():
    here = sys.argv[2:] == ["here"]
    if len(sys.argv) < 2 or not (here or set(sys.argv[2:]) <= set(SYSTEMS)):
        fail(f"usage: linux-install.py DIR [here | {'|'.join(SYSTEMS)} ...]")
    files = os.path.abspath(sys.argv[1])
    packages = glob.glob(f"{files}/piri-tui_*_{DEB_ARCH}.deb")
    check(len(packages) == 1, f"piri-tui's .deb in {files}: {packages}")
    new = os.path.basename(packages[0]).split("_")[1]
    cut_off(f"{files}/install.sh")

    fork = multiprocessing.get_context("fork")
    with tempfile.TemporaryDirectory(prefix="piri-install-") as www:
        os.mkdir(f"{www}/bad")
        for f in os.listdir(files):
            os.symlink(f"{files}/{f}", f"{www}/{f}")
            if f != "SHA256SUMS-linux":
                os.symlink(f"{files}/{f}", f"{www}/bad/{f}")
        with open(f"{files}/SHA256SUMS-linux") as good, open(f"{www}/bad/SHA256SUMS-linux", "w") as bad:
            bad.write(re.sub(r"(?m)^[0-9a-f]{64}", "0" * 64, good.read()))
        with open(f"{www}/feed.json", "w") as feed:
            json.dump({"version": new if older(new) else "99.0.0", "url": "", "sha256": ""}, feed)
        server = ThreadingHTTPServer(("0.0.0.0", 0), partial(Quiet, directory=www))
        fork.Process(target=server.serve_forever, daemon=True).start()
        if here:
            on(Here(), fresh, f"http://127.0.0.1:{server.server_address[1]}", new)
            print(f"PASS: Piri {new} on this {platform.machine()} machine ({platform.release()})")
            return
        code, out = docker("network", "create", "--subnet", SUBNET, NETWORK)
        check(code == 0 or "already exists" in out, out)
        url = f"http://{HOST}:{server.server_address[1]}"
        runs = {s: fork.Process(target=one, args=(s, url, new)) for s in sys.argv[2:] or SYSTEMS if s != ARCH or platform.machine() == "x86_64"}
        for process in runs.values():
            process.start()
        for process in runs.values():
            process.join()
        docker("network", "rm", NETWORK)
    broken = [s for s, process in runs.items() if process.exitcode != 0]
    check(not broken, f"Piri {new} on {platform.machine()}: {', '.join(broken)}")
    print(f"PASS: Piri {new} on {platform.machine()}: {', '.join(runs)}")


if __name__ == "__main__":
    main()
