#!/bin/bash
# One step of .github/workflows/wsl-try.yml, run as root inside a WSL 2
# distribution, from the repository's root. A trial: not for the main branches.
set -u
P=$PWD/target/packages
step=${1:-}
case $step in
  about)
    uname -r
    . /etc/os-release && echo "$PRETTY_NAME"
    cat /etc/wsl.conf
    systemctl is-system-running --wait
    systemctl --failed --no-pager --no-legend
    id; free -m | head -2; nproc
    ;;
  install)
    python3 tests/linux-install.py target/packages here
    ;;
  keep)
    # Piri once more, and a container that would come back by itself.
    curl -fsSL "file://$P/install.sh" | PIRI_RELEASE_URL="file://$P" sh 2>&1 | tail -6
    docker rm -f keep >/dev/null 2>&1
    docker run -d --name keep --restart unless-stopped public.ecr.aws/docker/library/busybox sleep 100000
    docker ps
    ;;
  state)
    date -u +%T; uptime; docker ps -a
    journalctl -u kiri -n 5 --no-pager -o cat
    ;;
  beside)
    echo "lock: $(grep -c '@kiri-engine-netns' /proc/net/unix), own engine: $(systemctl is-active kiri)"
    curl -fsSL "file://$P/install.sh" | PIRI_RELEASE_URL="file://$P" sh 2>&1 | tail -6
    echo "exit ${PIPESTATUS[1]}"
    ;;
  over)
    # Without the check, what the engine itself says.
    systemctl start kiri; sleep 12
    systemctl is-active kiri; journalctl -u kiri -n 6 --no-pager -o cat
    systemctl stop kiri
    ;;
  *) echo "no step $step" >&2; exit 2 ;;
esac
