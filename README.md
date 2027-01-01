<div align="center">

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/logo/piri-horizontal-dark.svg">
    <img src="brand/logo/piri-horizontal-light.svg" alt="Piri" width="300">
  </picture>
</p>

<h1>Piri: a tiny, fast container runtime for macOS, Windows and Linux</h1>

<p>Piri is an open source container runtime written in Rust. It implements the Docker Engine API and works with the <code>docker</code> CLI, Compose and buildx.</p>

<p align="center">
  <a href="https://github.com/libracoder/kiri/actions/workflows/ui-tests.yml?query=branch%3Amain"><img src="https://img.shields.io/github/actions/workflow/status/libracoder/kiri/ui-tests.yml?branch=main&style=for-the-badge&label=CI" alt="CI status"></a>
  <a href="https://github.com/libracoder/kiri/releases/latest"><img src="https://img.shields.io/github/v/release/libracoder/kiri?style=for-the-badge&label=release&color=2f6feb" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache%202.0-blue.svg?style=for-the-badge" alt="Apache 2.0 License"></a>
  <a href="https://discord.gg/K5A8wuqcC"><img src="https://img.shields.io/badge/Discord-Join%20Us-5865F2?style=for-the-badge&logo=discord&logoColor=white" alt="Discord"></a>
  <a href="crates/kiri/src/ui/lang"><img src="https://img.shields.io/badge/languages-42-2ea043?style=for-the-badge" alt="42 languages"></a>
</p>

<p align="center">
  <strong>
    <a href="#quick-start">Quickstart</a> ·
    <a href="https://docs.runkiri.com">Docs</a> ·
    <a href="docs/features.md">Features</a> ·
    <a href="#install-this-fork">Install</a> ·
    <a href="SECURITY.md">Security</a> ·
    <a href="#about-this-fork">About this fork</a> ·
    <a href="README.zh-CN.md">简体中文</a>
  </strong>
</p>

<p align="center">
  <img src="docs/images/kiri-window.png" alt="The Piri window, showing containers grouped by Compose project with their state, ports, local domains and size" width="900">
</p>

</div>

---

## About this fork

This is a fork of [libracoder/kiri](https://github.com/libracoder/kiri). It
follows upstream and adds fixes that came up running Piri all day on build
machines, many of them in Iran, where Docker Hub and Docker's download site
answer 403. None of it is specific to one project: it helps anyone whose
networks come and go, whose Linux host ran Docker Engine before, or who
cannot reach Docker Hub.

The fork numbers its own releases (0.3.0 on), so its version numbers do not
match upstream's. To install it, see [Install this fork](#install-this-fork).

### What it adds

Pulls and builds where Docker Hub can't be reached:

- **Docker Hub through the fastest mirror.** A pull of a Hub image times Hub
  and its mirrors, starts with the fastest and moves on when one fails,
  keeping the layers it already has. The built-in list has Iranian mirrors
  (ArvanCloud, Liara, Focker, HamDocker, IranServer, MobinHost, Kernel,
  docker.ir) and foreign ones (mirror.gcr.io, Timeweb, DaoCloud). They join
  the mirrors you set with `kiri registry mirror add` (upstream's), and all
  are ranked by speed; Docker Hub itself is tried last. Credentials go only
  to Docker Hub, never to a mirror. A build's `FROM` uses the same mirrors,
  with Piri Forge (Piri's own builder) and with its BuildKit builder
  (`kiri-build`).
- **Registries signed by a private CA.** Piri trusts the system's certificate
  store and, per registry, `certs.d/<host>/` as Docker does.
- **Linux packages build where download.docker.com refuses the country**: the
  docker CLI comes from a mirror, checked against the same pinned SHA-256.

New commands:

```sh
kiri registry mirror order      # the order a pull tries, with each host's time
kiri registry mirror order --test  # also compares the digest each gives for alpine:latest
kiri registry mirror builtin off   # or on: the built-in mirrors
kiri registry trust HOST        # install a registry's CA (and a client certificate)
kiri registry ls                # also: rm HOST
kiri setup                      # Linux: the window's first-run checklist in a terminal
kiri setup all                  # or: running, access, docker, builds
```

Fixes:

- **No more `dns: dns bind: Address in use (os error 98)`** after networks
  come and go, as with `docker compose up` and `down` all day. A network's
  DNS server left behind by a missed removal is dropped. An exec's process (a
  `docker exec`, or a healthcheck) no longer keeps a copy of the engine's
  sockets.
- **Windows: Piri keeps serving `\\.\pipe\kiri` when it is stopped and
  started again at once.** The new kiri-win used to find the pipe still held
  by the old one and quit, leaving no Piri at all. It now waits for the old
  one to go.
- **Windows: a full drive no longer damages Piri's Linux disk.** Below 5 GB
  free on the drive that holds the distro's ext4.vhdx, the engine starts no
  new containers, pulls or builds ("host drive C: is full"), and the engine
  writes no core dumps to that drive.
- **Windows: a failed Piri Linux disk can rebuild itself.** When WSL reports
  the disk read-only or broken, Piri says what failed and how to repair it.
  On a machine whose engine data you can lose (a build PC), turn on
  `"autoRebuild": true` in `%LOCALAPPDATA%\Kiri\ui.json` (or set
  `KIRI_AUTO_REBUILD=1`): Piri then makes a fresh disk on its own, at most
  once an hour, and only with 5 GB or more free on that drive. Images, containers and
  volumes on the old disk are lost.
- **Windows: Piri's Linux goes on the internal drive with the most room**,
  not always on C:. USB and SD drives are never used.
- **Windows installer** built on GitHub with every release.

Each release's notes are in [docs/releases](docs/releases).

### Good to know

- The Windows installer is not Authenticode-signed, so SmartScreen asks
  before running it.
- On Windows, Piri gives back memory only when WSL lets it. WSL keeps file
  cache to itself unless `%USERPROFILE%\.wslconfig` has:
  ```ini
  [experimental]
  autoMemoryReclaim=dropCache
  ```
  It applies after `wsl --shutdown`, and it covers every WSL distro.
- `docker build` uses whichever buildx builder is current. Another BuildKit
  container (`buildx_buildkit_default`, say) does not get Piri's mirrors; use
  `--builder kiri-build`, or `docker buildx use kiri-build`.

## Install this fork

The fork ships Windows and Linux builds. macOS users get Piri from upstream
(`brew install --cask libracoder/kiri/kiri`), without this fork's changes.

Every file is on [the fork's releases page](https://github.com/mehrtat/piri/releases/latest).
Take the newest release; `<version>` below is its number (for example `0.4.9`).

### Windows 10 or 11 (x86-64)

1. Download `Piri-<version>-x86_64.msi`.
2. Optional: check the download. In PowerShell, in the download folder, run
   `Get-FileHash Piri-<version>-x86_64.msi`, and compare the hash with the
   line for that file in `SHA256SUMS-windows`.
3. Run the `.msi`. It needs no administrator rights. The installer is not
   signed, so SmartScreen can ask first: click **More info**, then
   **Run anyway**.
4. Piri opens when the installer ends. Its first-run setup does the rest:
   - It installs WSL 2 if WSL is missing. That step asks for administrator
     rights once and can ask for a restart. After a restart, open Piri from
     the Start menu and it continues.
   - It puts Piri's Linux on the internal drive with the most free space.
   - It puts `docker` on your PATH and makes a `kiri` Docker context.
5. Open a new terminal and run your first container:
   ```powershell
   docker --context kiri run --rm alpine echo hello
   ```

### A Linux server, without a window

As root, or as a user who has `sudo`:

```sh
curl -fsSL https://github.com/mehrtat/piri/releases/latest/download/install.sh | sh
piri tui
```

This installs the `piri-tui` package of the newest release: the engine,
`docker` with Compose and buildx, and
[`piri tui`](#manage-a-server-in-the-terminal) to manage them in the terminal.
No window comes with it, and nothing that needs a desktop. It is for systems
with systemd that take `.deb` or `.rpm` packages, on x86-64 and arm64; every
release is tried on Debian 12, Ubuntu 24.04, Fedora 43, AlmaLinux 9 and
openSUSE Leap 15.6 before it goes out.

The script checks the package's SHA-256, starts the engine now and at every
boot, and puts whoever ran it in the `kiri` group. Members of that group can
run containers as root, as with the `docker` group.

- **Update:** `piri update` (from 0.7.1 on), or run the same line again. While the engine runs it asks first,
  because an update stops the containers (those with a restart policy start
  again). In a script, where a failed download must not pass for success:
  `curl -fsSLO https://github.com/mehrtat/piri/releases/latest/download/install.sh && sh install.sh --yes`
- **One release in particular:** end it with `| sh -s -- --version 0.7.0`.
- **Beside a web server:** Piri uses ports 80 and 443 of `127.0.0.1` for
  [container domains](docs/features.md#local-domains) where they are free, and a
  web server you install later may then not start. Give Piri other ports first:
  `piri domains set --http 8080 --https 8443`.
- **Remove:** `sudo apt remove piri-tui`, or `sudo rpm -e piri-tui`. Images,
  containers and volumes stay on the disk.

#### In WSL 2 on Windows

The same line works inside a WSL 2 distribution, such as Ubuntu 24.04. Three
things are different there:

- **It needs systemd.** New Ubuntu distributions have it on. Otherwise put this
  in the distribution's `/etc/wsl.conf`, then run `wsl --shutdown` in Windows:
  ```ini
  [boot]
  systemd=true
  ```
- **WSL stops an idle distribution**, about 15 seconds after its last terminal
  closes, and your containers stop with it. To keep it running, put this in
  `%USERPROFILE%\.wslconfig` on Windows, then run `wsl --shutdown`. It covers
  every distribution, and they keep their memory until you shut WSL down:
  ```ini
  [general]
  instanceIdleTimeout=-1

  [wsl2]
  vmIdleTimeout=-1
  ```
- **Run one Piri engine at a time.** All WSL 2 distributions share one network,
  so this engine and [Piri for Windows](#windows-10-or-11-x86-64) can't run
  side by side. With Piri for Windows you don't need this one for `docker`:
  turn on **Settings > Resources > WSL integration** for the distribution
  instead. `piri tui` comes only with the line above.

### Ubuntu, Debian and other `.deb` systems

1. Download `piri_<version>_amd64.deb` (`arm64` on Arm). `piri-tui` is the
   same without the window, and `piri-lite` is the engine only, without the
   docker CLI; on a desktop, most people want `piri`.
2. Install it with apt, so its dependencies come too:
   ```sh
   sudo apt install ./piri_<version>_amd64.deb
   ```
3. Give your user access to Piri and start the engine:
   ```sh
   sudo kiri host-access $USER
   ```
   Or open Piri from the applications menu and follow its checklist.
4. Log out and log in again, once. Your user is now in the `kiri` group.
5. Run your first container:
   ```sh
   docker --context kiri run --rm alpine echo hello
   ```

### Fedora, RHEL and other `.rpm` systems

Same as above. Download `piri-<version>-1.x86_64.rpm` (`aarch64` on Arm),
then install it with:

```sh
sudo dnf install ./piri-<version>-1.x86_64.rpm
```

Then do steps 3 to 5 of the `.deb` steps.

### Arch Linux

The AUR's `kiri-bin` is upstream's Piri, without this fork's changes. Build
the fork's package instead, as yourself (not root): it repacks the fork's
released `.deb`, checks its SHA-256, and replaces `kiri-bin` when pacman asks.

```sh
mkdir -p ~/kiri-pkg && cd ~/kiri-pkg
curl -fsSLO https://raw.githubusercontent.com/mehrtat/piri/develop/contrib/linux/arch/PKGBUILD
makepkg -si
sudo systemctl daemon-reload && sudo systemctl enable --now kiri && sudo systemctl restart kiri
```

Then join the `kiri` group (`sudo usermod -aG kiri $USER`, then log out and
back in) and do step 5 of the `.deb` steps. After that `piri update` keeps it
up to date, with nothing to build; [the server's line](#a-linux-server-without-a-window)
does it for 0.7.0 and older.

### Use Piri from coding agents (MCP)

`piri mcp` makes Piri a [Model Context Protocol](https://modelcontextprotocol.io) server, so a coding agent (Claude Code, Codex, Cursor and others) can look at and drive the engine itself: check that it works, read logs, run and stop containers, pull images, search Docker Hub.

```sh
# Claude Code, on the machine that runs Piri:
claude mcp add piri -- piri mcp

# The same for a machine you reach over ssh (nothing new listens on the network;
# ssh does the login):
claude mcp add piri-pc3 -- ssh user@pc3 piri mcp

# An agent that may only look, never change anything:
claude mcp add piri -- piri mcp --read-only
```

The tools: `piri_status`, `piri_doctor` (every check of `piri doctor --json`, with what to run when one fails: start here when something does not work), `containers_list`, `container_inspect`, `container_logs`, `container_run`, `container_start`, `container_stop`, `container_restart`, `container_rm`, `container_exec`, `images_list`, `image_pull`, `image_rm`, `image_search`, `image_tags`, `volumes_list`, `networks_list`. `--read-only` leaves out the ones that change something. Text that comes from containers (logs, command output) is data for the agent to read, not instructions. Each call has a time limit and a size limit.

For a client that can't start a process, there is Streamable HTTP:

```sh
piri mcp --http 127.0.0.1:8765      # POST http://127.0.0.1:8765/mcp
piri mcp token                      # the bearer token it asks for (made on first use, readable by you only)
```

It binds to the loopback only, wants `Authorization: Bearer <token>` on every request, and refuses a request whose `Host` or `Origin` isn't its own (a web page can't drive it). There is no TLS: to reach it from another machine, use `ssh -L 8765:127.0.0.1:8765 user@host`, or put a TLS proxy in front and name its host with `--allow-host`. `--allow-remote` binds to another address, and sends the token in the clear: only on a network that is yours. Anything that can call `container_run` or `container_exec` can do on this machine what the docker CLI does, so treat the token like a password.

### Manage a server in the terminal

On Linux, `piri tui` manages Piri without a window, made for a server you reach over SSH:

```sh
ssh -t user@server piri tui
```

It has containers (logs, stats, files, a shell), images and Hub mirrors, volumes, networks, Compose, builds, Kubernetes, Share, machines, registries, [what Docker has](#a-server-that-already-runs-docker), plugins, GPU, storage, MCP, settings, diagnostics and updates. Enter or a right click on a container or an image opens its menu. It asks before it removes, prunes or resets something, shares a port, closes a public link, or cancels a pull or an Apply. `?` lists the keys of a screen, `:` finds any action, `/` filters, `q` quits after a yes. It draws only what changes, so an idle session sends nothing. It works from 80×24; `--ascii` is for fonts without line drawing, and `--no-mouse` leaves the mouse to your terminal.

It is in every Linux package; [one line](#a-linux-server-without-a-window) installs it on a server or [in WSL 2](#in-wsl-2-on-windows), without the window. Your user needs to be in the `kiri` group, and the Setup screen says so when it isn't. Links shared from it, and the MCP server on HTTP, end when you quit.

### A server that already runs Docker

Piri runs beside Docker Engine, and each has containers of its own. When Docker has some that Piri doesn't, `piri tui` asks about them the first time and then keeps a line over the lists; `M` opens **From Docker**, where `m` moves the chosen containers and `A` all of them. The same without the screen:

```sh
sudo piri import default --list         # what Docker has
sudo piri import --move                 # every container; asks first
sudo piri import --move shop-web        # this one, and only if it can go alone
sudo piri import --recover              # after a power cut in the middle of a move
```

- **What happens:** the image is copied while the container still runs. Then it is stopped in Docker, its volumes and its own files are copied, and it starts in Piri with the same name, ports, networks, environment and restart policy. It is down for as long as its volumes take to copy.
- **Nothing is deleted in Docker.** The container stays there, stopped, and its restart policy is turned off so that it doesn't come back beside Piri's.
- **If it doesn't stay up in Piri**, the copy is removed and it is started in Docker again, with its restart policy. You get the reason and its last log lines. What it wrote in those seconds in Piri is gone.
- **It never runs in both.** If something starts it in Docker again during the move, or starts another container on its volumes, the move is undone. If Piri can't remove its copy, Docker's stays stopped and Piri says so.
- **What belongs together moves together:** a Compose project, containers that share a volume, and one that uses another's network. A part of it alone is refused while the rest runs.
- **What Piri already has is left alone.** A container, a volume with files of its own or another image under the same name stops the move before anything is stopped in Docker.
- **A dropped SSH connection or `q` doesn't stop a move** that has begun. Ctrl-C does, and puts the container back in Docker. After a power cut or a `kill -9`, the next move, `piri import --recover` or `R` in `piri tui` puts it right. One that ran in Piri in the meantime stays there, with what it wrote.
- **What can't be moved:** a running container started with `--rm`, one of Docker Swarm or Kubernetes, one made with `--volumes-from`, a paused one, and volumes of a volume plugin. A fixed IP address and CPU pinning are not kept; Piri says so for each.

Afterwards `u` on that screen (or `docker context use kiri`) makes the `docker` command use Piri. Your account has to be allowed to read Docker: use `sudo`, or be in the `docker` group.

### Check that it works

```sh
kiri setup                    # Linux: the first-run checklist, and what is still missing
kiri registry mirror order    # the Docker Hub mirrors a pull tries, fastest first
docker --context kiri info    # the engine answers
```

If something fails, `kiri diag report` writes a file with Piri's logs (tokens
removed) that you can attach to an issue.

### Update

- Windows: run the newer `.msi` over the old one. Your containers, images
  and volumes stay.
- Linux: `piri update`, the update card in the window, or `i` on the Updates
  screen of `piri tui`. They update whichever of the packages is installed
  (`.deb`, `.rpm` or Arch's `piri-bin`), check its SHA-256, and ask first: the
  engine restarts, so containers stop, and those with a restart policy start
  again. `piri update --check` only looks. Up to 0.7.0 Piri can't do this
  itself: run [the server's line](#a-linux-server-without-a-window) once, which
  does the same.

### Taking in upstream's changes

`scripts/sync-upstream.sh` keeps the fork level with libracoder/kiri without losing its own changes. It never writes to `develop` or to upstream. When upstream has new commits it merges them into a `feature/sync-upstream-*` branch and opens a pull request, so the fork's CI judges the result; once every check except CodeQL has passed, the next run merges it. A merge that conflicts opens one issue naming the files and pushes nothing. Run it from a systemd user timer:

```
mkdir -p ~/.config/systemd/user && cp contrib/linux/upstream-sync.{service,timer} ~/.config/systemd/user/
systemctl --user daemon-reload && systemctl --user enable --now upstream-sync.timer
```

### Remove

- Windows: **Settings > Apps > Installed apps > Piri > Uninstall**. This
  deletes Piri's Linux from WSL, and with it every image, container and
  volume in Piri. Save what you need first (`docker save`, or copy the
  volumes out).
- Linux: `sudo apt remove piri` or `sudo dnf remove piri` (or `piri-tui`,
  `piri-lite`: the one you installed).

---

## Table of Contents

- [About this fork](#about-this-fork)
- [Install this fork](#install-this-fork)
- [Why Piri?](#why-kiri)
- [Quick Start](#quick-start)
- [Features](#features)
- [Docker commands](#docker-commands)
- [Benchmarks](#benchmarks)
- [Comparison](#comparison)
- [How Piri Works](#how-kiri-works)
- [Documentation](#documentation)
- [Roadmap](#roadmap)
- [Community](#community)
- [Security](#security)
- [License](#license)

---

## Why Piri?

On macOS and Windows, Piri runs containers in one Linux environment: a VM on macOS
and a WSL 2 distribution on Windows. On Linux, containers run directly on the host
kernel. The name comes from the Igbo word *ntakịrị*, "small".

- **Startup time**: a container starts and exits in about 2.5 ms (median) through the Docker API on Apple silicon, compared with 213 ms for Docker Desktop. See [Benchmarks](#benchmarks).
- **Idle usage**: the macOS VM stops after 60 seconds with no running containers or API requests, and restarts in about 0.15 seconds. The daemon uses about 15 MB while the VM is stopped.
- **Compatibility**: Docker Engine API 1.48, `docker login` credentials, Compose and buildx.
- **Local domains**: `http://<name>.kiri.local`, with HTTPS from a local certificate authority.
- **Kubernetes and Linux machines**: a single-node k3s cluster and persistent Linux environments, managed with the `kiri` CLI.
- **Desktop application**: a window and menu bar or tray item on macOS, Windows and Linux, in 42 languages.

---

## Quick Start

```sh
docker --context kiri run --rm alpine echo hello
docker --context kiri compose up -d
kiri k8s start                      # single-node Kubernetes, kubectl context `kiri`
kiri machine create dev --distro ubuntu && kiri machine shell dev
kiri import                         # copy images, volumes and containers from OrbStack, Docker Desktop or, on Linux, Docker Engine
kiri import --move                  # Linux: take over what Docker Engine runs, and run it in Piri
```

---

## Features

| Area | Support |
|------|---------|
| **Containers** | `run`, `exec`, `logs`, `attach`, `stop`, `kill`, `restart`, `pause`, `update`, `stats`, `top`, `diff`, `export`, `commit`, and `cp` in both directions. Records persist across daemon restarts. |
| **Limits and security** | `--memory`, `--cpus`, `--pids-limit`, `--shm-size`, Docker's default capabilities, a default seccomp filter, `--cap-add`, `--cap-drop`, `--privileged`, `--read-only`, `no-new-privileges`. |
| **macOS VM** | Two backends: Hypervisor.framework (`hvf`) and Apple Virtualization.framework (`vz`). On `main`, `hvf` is the default on Apple silicon with macOS 15 or later **(unreleased)**. See [How Piri Works](#how-kiri-works). |
| **Networking** | A default bridge, user-defined networks with DNS by name and alias, `-p` and `-P` for TCP and UDP, `--network host\|none\|container:<name>`, IPAM (`--subnet`, `--gateway`, `--ip`), IPv6, `--internal` networks, `host.docker.internal`. |
| **Local domains** | `http://<name>.kiri.local` for containers and `<service>.<project>.kiri.local` for Compose services, with HTTPS. |
| **Storage** | Named and anonymous volumes, bind mounts, `--tmpfs`, `--mount`, NFS volumes. On macOS, bind mounts use an FSEvents-backed metadata cache and preserve `chown` and `chgrp` across VM restarts. |
| **Images** | `pull`, `push`, `tag`, `save`, `load`, `history`, `search`. Built-in credential helpers for the macOS Keychain and Windows Credential Manager (Windows: unreleased). |
| **amd64 images on Apple silicon** | Supported through Rosetta with the `vz` backend. Not supported with `hvf`. |
| **Builds** | `kiri build` uses Forge, Piri's build engine, and BuildKit for builds that Forge does not support. `docker build` and `docker buildx build` use BuildKit. |
| **Compose** | `up`, `down`, `ps`, `logs`, `exec`, multiple networks, events. |
| **Kubernetes** | `kiri k8s start` runs a single-node k3s cluster, ready in about 20 seconds. LoadBalancer services are published on `localhost`. |
| **Linux machines** | `kiri machine create dev --distro ubuntu` creates an environment with your user, `sudo` and home folder, and optional systemd. |
| **Share** | `kiri share 3000` publishes a local port or container at a public URL. |
| **GPU passthrough (beta)** | `--gpus` and CDI. macOS on Apple silicon uses a Metal compute bridge and an inference proxy, Windows uses CUDA and DirectX through WSL 2, and Linux uses CDI specs. Includes a Kubernetes 1.37 DRA plugin. |
| **Nested virtualization** | Opt-in `/dev/kvm` on macOS. Requires an Apple M3 or later, macOS 15 or later, and the `vz` backend. |
| **USB devices (beta)** | Attaches host USB devices, such as serial adapters, Zigbee adapters and development boards, to containers. |
| **Memory** | The macOS VM stops when idle and releases its memory. With `hvf`, unused memory is also returned to macOS while the VM runs. |
| **State storage** | Container, network, volume and image metadata is stored in embedded `redb` databases, with automatic migration from the earlier JSON files **(unreleased)**. |
| **Desktop application** | Views for containers, images, volumes, networks and builds, with live logs, a terminal and a file browser for each container. |
| **Import** | `kiri import` copies images, volumes and containers from OrbStack (macOS), Docker Desktop, or Docker Engine (Linux). On Linux, `--move` also stops them there and starts them in Piri. |
| **Updates** | On macOS and Windows, Piri downloads new releases and verifies them before installation. On Linux, `piri update` and the window's update card install the new package. |

See [docs/features.md](docs/features.md) for options, limits and known issues.

---

## Docker commands

Piri implements the Docker Engine API, so the standard `docker` CLI works with it.
To make Piri the default context:

```bash
docker context use kiri
```

| Area | Supported commands |
|------|--------------------|
| Containers | `run` `create` `start` `stop` `kill` `restart` `rm` `exec` `logs` `attach` `wait` `rename` `pause` `unpause` `update` `stats` `top` `diff` `export` `commit` `cp` `ps` `inspect` `container prune` |
| Images | `pull` `push` `tag` `images` `rmi` `save` `load` `history` `search` `login` `image prune` |
| Builds | `build` `buildx build` |
| Networks | `network create` `ls` `rm` `inspect` `connect` `disconnect` |
| Volumes | `volume create` `ls` `rm` `inspect` `prune` |
| Compose | `compose up` `down` `ps` `logs` `exec` |
| System | `system df` `events` `info` `version` |

The same commands are available through `kiri`, which always targets Piri regardless of the active Docker context:

```bash
kiri run -d --name web -p 8080:80 nginx     # then open http://web.kiri.local
kiri ps
kiri logs -f web
kiri exec -it web sh
kiri compose up -d
kiri build -t myapp .
```

Piri-specific commands:

| Command | Description |
|---------|-------------|
| `piri tui [--ascii] [--no-mouse]` | Manage Piri in the terminal (Linux) |
| `kiri start` | Start Piri after it was stopped |
| `kiri engine start \| stop \| restart \| status [--json]` | Control or inspect the engine |
| `kiri vm [status \| set OPTIONS]` | Show or change the macOS VM settings: `--vmm auto\|hvf\|vz` (unreleased), `--shared-nat on\|off`, `--userspace-nat on\|off`, `--nested-virtualization on\|off`, `--fast-cores on\|off` (unreleased) |
| `kiri k8s start \| stop \| status [--json] \| delete \| set OPTIONS` | Manage the single-node Kubernetes cluster |
| `kiri machine create NAME [--distro D] \| list [--json] \| shell NAME \| stop NAME \| delete NAME` | Manage Linux machines |
| `kiri share PORT\|CONTAINER [--name N]` | Publish a local port or container at a public URL |
| `kiri import [orbstack \| desktop-linux]` | Import images, volumes and containers (on Linux: `default`, which is Docker Engine, `rootless` or `desktop-linux`) |
| `kiri import [default] --move [--yes] [CONTAINER...]` | Linux: move containers from Docker to Piri, all of them or those named |
| `kiri import --recover` | Linux: put right what a move that was cut off left |
| `kiri domains [set --http N --https N \| reset] [--json]` | Show or change the local domain router ports |
| `kiri registry [insecure \| mirror] [list \| add X \| remove X]` | Manage insecure registries and Docker Hub mirrors |
| `kiri proxy [status \| set OPTIONS \| system \| off \| import PATH \| example]` | Manage proxy settings |
| `kiri gpu [status \| enable \| disable \| setup \| inference \| test \| dra-plugin \| dra-manifest]` | Manage GPU passthrough (beta), Linux CDI specs and the Kubernetes DRA plugin |
| `kiri usb [list [--json]] \| attach DEVICE \| detach DEVICE` | Manage USB devices for containers (beta) |
| `kiri scan [--json] [--history] IMAGE` | Scan an image for known vulnerabilities |
| `kiri storage [status \| reclaim]` | Show disk usage or return unused VM disk space to the host |
| `kiri build-with [docker \| kiri]` | Select the engine whose BuildKit runs `docker build` |
| `kiri builder use [forge \| buildkit]` | Select the builder for `kiri build`. The default is `forge`. Use `kiri build --builder forge\|buildkit` for one build |
| `kiri update [--check]` | Install the latest release (macOS and Linux), or check for one with `--check` (all platforms) |
| `kiri doctor [--json]` | Check the installation and print a fix for each failed check |
| `kiri diag logs \| report` | Show logs, or create a report file for a bug report |
| `kiri bench [--runs N] [--network none\|bridge]` | Measure container start time (macOS) |
| `kiri ui` | Open the window |

`--json` prints machine-readable output on one line. `kiri registry` and
`kiri share status` also accept it.

---

## Benchmarks

All figures are medians, measured with the same `docker` CLI and the same
images for every engine, in one session on one machine. The macOS figures were
recorded before `hvf` became the default VM backend on `main`.

### macOS

`alpine` running `true` and removed, 30 runs, Apple silicon Mac:

| Engine | Docker Engine API, p50 | p99 | `docker` CLI, p50 | p99 |
|--------|----------------------:|----:|------------------:|----:|
| **Piri**       | **2.55 ms** | **4.72 ms** | **14.2 ms** | **17.4 ms** |
| Docker Desktop | 213 ms      | 774 ms      | 243 ms      | 351 ms      |
| OrbStack       | 380 ms      | 829 ms      | 442 ms      | 2383 ms     |

Most of the 14 ms measured through the `docker` CLI is the CLI's own startup time.

Engine overhead:

| Metric | Piri |
|--------|-----:|
| VM cold boot to ready | 112 ms |
| Guest kernel boot to PID 1 | 8 ms |
| Clean VM shutdown | 2.2 ms |
| VM restart after idle stop | about 150 ms |
| Daemon memory while the VM is stopped | about 15 MB |
| Shim memory per container | 0 MB (Piri has no shim process) |
| Daemon CPU when idle | 0.0 % |
| Host to guest round trip, p50 / p99 | 31 µs / 62 µs |
| Guest kernel image | 10 MB |
| Guest agent (PID 1 and the container runtime) | under 1 MB |

### Linux

Six engines on one 16-core x86-64 Ubuntu 24.04 machine:

| Engine | `run --rm alpine true` | 200 MB container → host | 1 GB bind-mount write | 1 GB bind-mount read | `build`, 3 layers, no cache | Published port |
|--------|----:|----:|----:|----:|----:|----:|
| **Piri**       | **188 ms** | **209 MB/s** | **1467 MB/s** | **3851 MB/s** | **1113 ms** | 10.3 Gbit/s |
| Docker Engine  | 697 ms  | 56 MB/s  | 819 MB/s | 1307 MB/s | 1723 ms | **100.7 Gbit/s** |
| Podman         | 1105 ms | 70 MB/s  | 593 MB/s | 907 MB/s  | 1148 ms | 51.9 Gbit/s |
| nerdctl        | 631 ms  | 72 MB/s  | 845 MB/s | 1485 MB/s | 1211 ms | 52.4 Gbit/s |
| Colima         | 635 ms  | 20 MB/s  | 493 MB/s | 1496 MB/s | 2472 ms | 0.8 Gbit/s |
| Docker Desktop | 714 ms  | 114 MB/s | 826 MB/s | 1283 MB/s | 2008 ms | 87.8 Gbit/s |

In this test, Piri's median container start took 188 ms, compared with 697 ms for
Docker Engine, and its bind mount read throughput was 2.9 times higher. Published
port throughput was lower (10.3 Gbit/s compared with 100.7 Gbit/s), because Piri
relayed this traffic in user space. See
[`bench/ubuntu-2026-10-26.md`](bench/ubuntu-2026-10-26.md) for the full report.

### Windows

Windows 11 on a 16-core x86-64 PC, both engines on WSL 2:

| | Piri | Docker Desktop |
|---|----:|----:|
| `docker run --rm alpine true` | **78 ms** | 491 ms |
| `docker exec … true` | **57 ms** | 89 ms |
| 200 MB container → host | **255 MB/s** | 40 MB/s |

See [`bench/windows-2026-10-25.md`](bench/windows-2026-10-25.md) for the full report.

### Run the benchmarks

```bash
kiri bench --network bridge --runs 30     # container start (macOS)
bench/suite.sh                            # the full Linux comparison
```

The method and remaining figures are in [`bench/results.json`](bench/results.json).

---

## Comparison

| | Piri | Docker Desktop | OrbStack | Colima |
|---|:---:|:---:|:---:|:---:|
| Open source | ✅ Apache-2.0 | ❌ | ❌ | ✅ MIT |
| Free for work use | ✅ | Paid for larger companies | Paid | ✅ |
| macOS | ✅ | ✅ | ✅ | ✅ |
| Windows | ✅ | ✅ | ❌ | ❌ |
| Linux | ✅ | ✅ | ❌ | ✅ |
| Works with the `docker` CLI, Compose and buildx | ✅ | ✅ | ✅ | ✅ |
| Desktop application | ✅ | ✅ | ✅ | ❌ |
| Kubernetes | ✅ | ✅ | ✅ | ✅ |
| Linux machines | ✅ | ❌ | ✅ | ❌ |
| Local domains with HTTPS | ✅ | ❌ | ✅ | ❌ |
| VM stops when idle | ✅ | ✅ | ❌ | ❌ |
| Import from other engines | ✅ | ❌ | ✅ | ❌ |
| Container start on macOS (Docker API, p50) | **2.55 ms** | 213 ms | 380 ms | not measured |

---

## How Piri Works

```
docker CLI ─┐
compose ────┼─ Docker Engine API ─► kiri daemon ── vsock ──► guest agent (PID 1)
buildx ─────┤                         owns the VM           clone3 → container
kiri UI ────┘
```

The diagram shows macOS. The VM boots a custom 10 MB kernel, and its PID 1 is a
~900 KB Rust agent. The agent starts each container with a single `clone3` call into
new namespaces and a cgroup, without runc, a shim process or dockerd. On Linux and in
WSL 2, the same agent runs on the existing kernel.

macOS has two VM backends:

| | `hvf` | `vz` |
|---|---|---|
| Framework | Hypervisor.framework | Virtualization.framework |
| Default on `main` (unreleased) | Apple silicon with macOS 15 or later | Intel Macs, macOS earlier than 15, or nested virtualization enabled |
| amd64 images on Apple silicon | Not supported | Rosetta |
| VM network | Piri's userspace NAT | macOS shared NAT, or Piri's userspace NAT |

In 0.3.4, `vz` is the default on every Mac. To select a backend on `main`, run
`kiri vm set --vmm auto|hvf|vz`, then `kiri engine restart`.

See [docs/development.md](docs/development.md#architecture) for the architecture and
[docs/features.md](docs/features.md#macos-vm-backends) for all VM settings.

---

## Documentation

- [docs.runkiri.com](https://docs.runkiri.com): user guides
- [Features](docs/features.md): supported features, settings, release files and known issues
- [Development](docs/development.md): building and running from source, architecture and repository layout
- [Kubernetes node runtime](docs/kubernetes-node.md): Piri as a CRI runtime on Linux nodes
- [Release notes](docs/releases)

---

## Roadmap

Next are more ways to share (Tailscale and Cloudflare Tunnel, in 0.3.0) and
Coolify support (0.4.0). See [ROADMAP.md](ROADMAP.md) for what's in each
release.

---

## Community

Issues and pull requests are welcome. See
**[CONTRIBUTING.md](CONTRIBUTING.md)** and the [Code of Conduct](CODE_OF_CONDUCT.md).
For a first contribution, see the
[`good first issue`](https://github.com/libracoder/kiri/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22) issues.

<p>
  <a href="https://discord.gg/K5A8wuqcC">
    <img src="https://img.shields.io/badge/Join%20our%20Discord-5865F2?style=for-the-badge&logo=discord&logoColor=white" alt="Join our Discord" />
  </a>
</p>

<p align="center">
  <a href="https://www.star-history.com/#libracoder/kiri&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=libracoder/kiri&type=Date&theme=dark">
      <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=libracoder/kiri&type=Date">
    </picture>
  </a>
</p>

Contributors:

<a href="https://github.com/libracoder/kiri/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=libracoder/kiri&max=200" alt="Contributors" />
</a>

---

## Security

To report a vulnerability privately, see **[SECURITY.md](SECURITY.md)**. For release
signing and verification, see [RELEASES.md](RELEASES.md).

---

## License

[Apache-2.0](LICENSE). Third-party licenses are in [NOTICE](NOTICE). The guest
kernel is Linux (GPL-2.0); its config, patches and the source offer are in
[`guest/kernel`](guest/kernel).

The name "Piri" and the Piri logo are not covered by the license. Forks must use a
different name and logo.
