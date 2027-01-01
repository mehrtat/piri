#!/usr/bin/env python3
"""The published release: the README's line and `piri update`, over the release
before it. A trial for its own branch."""
import importlib.util, os, platform, sys
here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("li", f"{here}/linux-install.py")
li = importlib.util.module_from_spec(spec); spec.loader.exec_module(li)
NEW, OLD, system = sys.argv[1], sys.argv[2], sys.argv[3]
REPO = "https://github.com/mehrtat/piri/releases"
LINE = f"{REPO}/latest/download/install.sh"
RUN = "docker run --rm mirror.gcr.io/library/busybox echo in-42"
li.docker("network", "create", "--subnet", li.SUBNET, li.NETWORK)
m = li.Machine(system, "fresh"); m.build(); m.boot()
if system == li.ARCH:
    name, old = "piri-bin", "https://raw.githubusercontent.com/mehrtat/piri/v0.7.1/contrib/linux/arch/PKGBUILD"
    RUN = f". /etc/profile.d/kiri.sh && {RUN}"
    m.ok("the old one is built", f"mkdir -p /var/tmp/p && cd /var/tmp/p && curl -fsSL {old} > PKGBUILD && makepkg --nodeps --noconfirm")
    m.ok("and installed", "pacman -Sy && pacman -U --noconfirm /var/tmp/p/*.pkg.tar.zst && systemd-sysusers && systemctl daemon-reload && kiri host-access tester", user="root")
else:
    name = "piri-tui"
    m.ok("the old one is installed", f"{m.get} {REPO}/download/v{OLD}/install.sh | sh -s -- --version {OLD}", 0, f"Piri {OLD} is ready.")
li.check(m.package(name) == OLD, m.package(name))
m.ok("a container that stays", f"{RUN.split('docker run')[0]}docker volume create kept", 0, "kept")
print(m.sh("piri update --check")[1])
before = m.pid()
m.answer("the README's line updates it after a yes", "y", 0, f"Piri {NEW} is ready.", f"{m.get} {LINE} | sh")
li.check(m.package(name) == NEW and m.pid() != before, f"{m.package(name)} {before} {m.pid()}")
m.ok("its version", "piri --version", 0, NEW)
m.ok("a container", RUN, 0, "in-42")
m.ok("the volume", RUN.split("docker run")[0] + "docker volume ls -q", 0, "kept")
tui = li.Tui(None, dict(os.environ), argv=m.argv(m.who, "piri", "tui", tty=True))
tui.until("● running", 60); tui.leave(); print("ok: piri tui")
m.ok("piri update --check", "piri update --check", 0, f"Piri {NEW} is up to date")
m.ok("piri update", "piri update", 0, f"Piri {NEW} is up to date")
if m.deb:
    # The new program in the old package's place: its updater, with the published files.
    file = f"piri-tui_{OLD}_{li.DEB_ARCH}.deb"
    m.ok("the old package again, with the new program", f"cp /usr/bin/kiri /var/tmp/new && cd /var/tmp && curl -fsSL {REPO}/download/v{OLD}/{file} > {file} && dpkg --force-downgrade -i {file}; systemctl stop kiri; cp /var/tmp/new /usr/bin/kiri && systemctl start kiri", user="root")
    li.check(m.package(name) == OLD, m.package(name))
    m.sh("echo '{\"version\":\"99.0.0\",\"url\":\"\",\"sha256\":\"\"}' > /var/tmp/feed.json; cd /var/tmp && setsid python3 -m http.server 8123 >/dev/null 2>&1 &", "root")
    m.ok("piri update with the published package", f"sleep 1; KIRI_UPDATE_URL=http://127.0.0.1:8123/feed.json PIRI_RELEASE_URL={REPO}/latest/download piri update --yes", 0, f"Piri {NEW} is ready.")
    li.check(m.package(name) == NEW, m.package(name))
m.stop()
print("PASS")
