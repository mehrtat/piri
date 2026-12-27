#!/bin/sh
# Lets this account log in to this machine over SSH, as a member of the engine's
# group: what tests/tui/live.py uses. Only for a throwaway CI runner.
set -eu
[ "${GITHUB_ACTIONS:-}" = true ] || { echo "only for a CI runner: it changes groups and SSH keys" >&2; exit 1; }
if [ ! -x /usr/sbin/sshd ]; then
  sudo apt-get update -qq
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq openssh-server >/dev/null
fi
sudo usermod -aG kiri "$USER"
mkdir -p "$HOME/.ssh"
ssh-keygen -q -t ed25519 -N '' -f "$HOME/.ssh/piri-tui"
cat "$HOME/.ssh/piri-tui.pub" >> "$HOME/.ssh/authorized_keys"
chmod 700 "$HOME/.ssh"
chmod 600 "$HOME/.ssh/authorized_keys"
# sshd refuses a key under a home folder others can write to.
chmod go-w "$HOME"
sudo systemctl start ssh
