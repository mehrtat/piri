#!/bin/sh
# Installs Piri on a Linux server, without a window: the engine, the docker
# command with Compose and buildx, and `piri tui` to manage it in a terminal.
#
#   curl -fsSL https://github.com/mehrtat/piri/releases/latest/download/install.sh | sh
#
# Run it again to update. It is for systems with systemd that take .deb or .rpm
# packages, on x86-64 and arm64. It downloads one package (piri-tui) of the
# release, checks its SHA-256, gives it to the system's package manager, starts
# the engine, and lets whoever ran it use the engine. A Piri package that is
# here already is updated and stays the one it is. On Arch Linux it only updates
# piri-bin, which is first built from its PKGBUILD.
#
# `piri update` runs this file too, from inside the program (crates/kiri/src/
# update.rs), with --update.
#
# Options go after `sh -s --`; `--help` lists them.
#
# Everything is in functions and the last line calls them, so a download that
# was cut short runs nothing.
set -eu
# Nobody else may write what root installs, whatever the caller's umask is.
umask 022

REPO=https://github.com/mehrtat/piri

usage() {
  cat <<EOF
Installs Piri without a window, or updates it:
  curl -fsSL $REPO/releases/latest/download/install.sh | sh
  curl -fsSL $REPO/releases/latest/download/install.sh | sh -s -- [options]

  --version X.Y.Z  that release instead of the newest
  --yes            update a running engine without asking (its containers stop)
  --update         only update a Piri package that is here
  --help           this text

PIRI_RELEASE_URL names another place that has the release's files.
EOF
}

say() { printf '%s\n' "$@"; }
die() { printf 'piri: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

# This script is what stdin holds, so an answer comes from the terminal.
ask() {
  [ -z "$yes" ] || return 0
  if [ -n "$update" ]; then again="piri update --yes"; else again="… | sh -s -- --yes"; fi
  (exec </dev/tty) 2>/dev/null || die "nothing was changed: there is no terminal to ask on. To go on without asking, add --yes: $again"
  printf '%s [y/N] ' "$1" >/dev/tty
  answer=
  read -r answer </dev/tty || :
  case $answer in [Yy] | [Yy][Ee][Ss]) return 0 ;; esac
  return 1
}

# The package manager that installed itself is the system's; another one may be
# here as a mere tool. (rpm by its file: openSUSE has a package rpm-ndb too.)
package_format() {
  if dpkg-query -W dpkg; then format=deb
  elif rpm -qf /usr/bin/rpm; then format=rpm
  elif pacman -Qq pacman; then format=arch
  else format=none
  fi >/dev/null 2>&1
}

# "NAME VERSION" of the Piri package that is installed, and its state where a
# .deb's installation broke off. The names without the "p" are from before the
# rebrand.
installed() {
  if [ "$format" = arch ]; then
    pacman -Q piri-bin 2>/dev/null | sed 's/-[^-]*$//'
    return
  fi
  for p in piri piri-tui piri-lite kiri kiri-lite; do
    if [ "$format" = deb ]; then
      # shellcheck disable=SC2016 # dpkg-query's own fields
      dpkg-query -W -f '${Package} ${Version} ${db:Status-Status}\n' "$p" 2>/dev/null |
        sed -e '/ not-installed$/d' -e '/ config-files$/d' -e 's/ installed$//'
    elif rpm -q "$p" >/dev/null 2>&1; then
      rpm -q --qf '%{NAME} %{VERSION}\n' "$p"
    fi
  done | head -n 1
}

fetch() { # url file [quiet]
  # The snap's curl can't write to /tmp.
  case $(command -v curl || :) in /snap/*) can_curl='' ;; '') can_curl='' ;; *) can_curl=1 ;; esac
  if [ -n "$can_curl" ]; then
    if [ -z "${3:-}" ] && [ -t 2 ]; then show=--progress-bar; else show=-sS; fi
    # A download that stands still for a minute begins again.
    curl -fL "$show" --retry 3 --connect-timeout 20 --speed-limit 1 --speed-time 60 --proto-redir '=https' -o "$2" "$1"
  elif have wget; then
    wget -q --tries=3 --timeout=60 -O "$2" "$1"
  else
    die "this needs curl (not the snap) or wget"
  fi
}

install_package() { # file [alone: without what the package recommends]
  if [ "$format" = deb ]; then
    # A new server may be busy with its first updates: wait for them.
    $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -o DPkg::Lock::Timeout=600 ${2:+--no-install-recommends} "$1"
  elif [ "$format" = arch ]; then
    $sudo pacman -U --noconfirm "$1"
  elif have dnf; then
    $sudo dnf install -y ${2:+--setopt=install_weak_deps=False} "$1"
  elif have zypper; then
    $sudo zypper --non-interactive install --allow-unsigned-rpm ${2:+--no-recommends} "$1"
  else
    $sudo yum install -y "$1"
  fi </dev/null
}

main() {
  version='' yes='' update=''
  while [ $# -gt 0 ]; do
    case $1 in
      --version) [ $# -gt 1 ] || die "--version needs one, such as 0.7.0"; version=$2; shift ;;
      --version=*) version=${1#*=} ;;
      -y | --yes) yes=1 ;;
      --update) update=1 ;;
      -h | --help) usage; return 0 ;;
      *) usage >&2; return 2 ;;
    esac
    shift
  done
  version=${version#v}
  case $version in *[!0-9A-Za-z.-]*) die "not a version: $version" ;; esac

  [ "$(uname -s)" = Linux ] || die "this is for Linux. For other systems see $REPO"
  sudo='' user=$(id -un)
  if [ "$(id -u)" = 0 ]; then
    # The window asks for the password with pkexec, which leaves a number.
    if [ -n "${PKEXEC_UID:-}" ]; then user=$(getent passwd "$PKEXEC_UID" | cut -d: -f1); fi
    user=${SUDO_USER:-$user}
  elif have sudo; then sudo=sudo
  else die "run this as root: there is no sudo here"
  fi

  package_format
  case $format in
    deb) arch=$(dpkg --print-architecture) ;;
    rpm | arch) arch=$(uname -m) ;;
    *) die "Piri comes as a .deb or an .rpm, and this system takes neither: $REPO/releases" ;;
  esac
  if [ ! -d /run/systemd/system ]; then
    case $(uname -r) in
      *microsoft*) die "Piri's engine is a systemd service, and this WSL 2 distribution runs without systemd. Put these two lines in its /etc/wsl.conf, run  wsl --shutdown  in Windows, and try again:
[boot]
systemd=true" ;;
    esac
    die "Piri's engine is a systemd service, and systemd is not running here"
  fi
  # One engine to a network, and all WSL 2 distributions share theirs. It has
  # port 47391 (B91F) of the loopback from its start. Only root's counts (the
  # 0 after the timers): another user's program there is no engine.
  if grep -Eq ' 0100007F:B91F 00000000:0000 0A [^ ]+ [^ ]+ [^ ]+ +0 ' /proc/net/tcp && ! systemctl is-active --quiet kiri; then
    die "another Piri engine is running on this machine (in WSL 2: Piri for Windows, or one in another distribution), and there can be only one. Stop it, then run this again. (It has port 47391 of 127.0.0.1.)"
  fi

  here=$(installed)
  if [ -z "$here" ]; then
    [ "$format" != arch ] || die "piri-bin is not installed. On Arch Linux it is first built from its PKGBUILD: $REPO#arch-linux"
    [ -z "$update" ] || die "no Piri package is installed here, so there is none to update. The releases are at $REPO/releases"
  fi
  old=${here#* }
  old=${old%% *}
  case ${here%% *} in
    '') name=piri-tui ;;
    kiri) name=piri ;;
    kiri-lite) name=piri-lite ;;
    *) name=${here%% *} ;;
  esac

  if [ -n "${PIRI_RELEASE_URL:-}" ]; then from=${PIRI_RELEASE_URL%/}
  elif [ -n "$version" ]; then from=$REPO/releases/download/v$version
  else from=$REPO/releases/latest/download
  fi
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM HUP
  # apt reads the package as a user of its own.
  chmod 755 "$tmp"
  fetch "$from/SHA256SUMS-linux" "$tmp/sums" quiet ||
    die "no list of packages at $from. The releases are at $REPO/releases"
  if [ "$format" = deb ]; then file="${name}_[0-9][0-9A-Za-z.~+-]*_$arch\\.deb"
  elif [ "$format" = arch ]; then file="$name-[0-9][0-9A-Za-z._]*-[0-9][0-9.]*-$arch\\.pkg\\.tar\\.zst"
  else file="$name-[0-9][0-9A-Za-z.~+]*-[0-9][0-9A-Za-z.]*\\.$arch\\.rpm"
  fi
  line=$(grep -E "^[0-9a-f]{64}  $file\$" "$tmp/sums" | head -n 1)
  [ -n "$line" ] || die "that release has no $name package for $arch (piri-tui came with 0.7.0, piri-bin with 0.7.1)"
  file=${line#*  }
  new=${file#"$name"?}
  new=${new%%[_-]*}

  restart=''
  if [ "$here" = "$name $new" ]; then
    say "Piri $new is installed already (the package $name)."
  else
    # The engine's records only move forward.
    if [ -n "$old" ] && [ "$old" != "$new" ] && [ "$(printf '%s\n' "$old" "$new" | sort -V | tail -n 1)" = "$old" ]; then
      die "Piri $old is installed. Going back to $new is not possible: an older engine can't read its data"
    fi
    if [ -n "$here" ]; then say "Updating $here to $new."; else say "Installing Piri $new (the package $name)."; fi
    if systemctl is-active --quiet kiri; then
      say "Piri's engine is running, and an update restarts it: containers stop, and those with a" \
        "restart policy start again. Going back to an older version afterwards is not possible."
      ask "Go on?" || die "nothing was changed"
      # The .deb and the .rpm restart it themselves; a pacman package doesn't.
      if [ "$format" = arch ]; then restart=--restart; fi
    fi
    fetch "$from/$file" "$tmp/$file" || die "couldn't download $from/$file: nothing was installed"
    (cd "$tmp" && printf '%s\n' "$line" | sha256sum -c -) >/dev/null 2>&1 ||
      die "$file is not the file the release lists (its SHA-256 differs): nothing was installed"
    # A first install also takes what the package recommends (AppArmor's or
    # SELinux's part), or does without, as when the system's list of packages is
    # too old to find it. An update brings in nothing that was left out before.
    # What is installed then decides, not the exit status: that can be about
    # another package, or say that a restart is due.
    if [ -z "$old" ]; then install_package "$tmp/$file" || :; fi
    [ "$(installed)" = "$name $new" ] || install_package "$tmp/$file" alone || :
    [ "$(installed)" = "$name $new" ] || die "$file was not installed: the lines above say why"
  fi

  # The kiri group, the engine now and at every boot, and access without
  # logging in again; 10 says that this system can't do the last.
  code=0
  [ -z "$restart" ] || $sudo systemctl daemon-reload
  $sudo /usr/bin/kiri host-access ${restart:+"$restart"} "$user" </dev/null || code=$?
  case $code in
    0) say "" "Piri $new is ready." ;;
    10) say "" "Piri $new is ready. Log out and in once, so that $user may use it." ;;
    *)
      say "" "The last lines of the engine's log (${sudo:+sudo }journalctl -u kiri):"
      $sudo journalctl -u kiri -n 8 --no-pager -o cat </dev/null || :
      die "Piri $new is installed, but not set up: the error above says why. Then run this again"
      ;;
  esac
  say "  Manage it:  piri tui" "  Update it:  piri update"
  case $format in deb) remove="apt-get remove" ;; arch) remove="pacman -R" ;; *) remove="rpm -e" ;; esac
  say "  Remove it:  ${sudo:+sudo }$remove $name"
}

main "$@"
