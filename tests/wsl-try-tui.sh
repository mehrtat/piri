#!/bin/sh
# `kiri tui` in Piri for Windows' own WSL distribution (Alpine, busybox).
export HOME=/var/lib/kiri-daemon TERM=xterm-256color LANG=C.UTF-8
echo "engine: $(kiri version 2>&1 | head -3 | tr '\n' ' ')"
command -v script || exit 0
(sleep 8; printf q; sleep 2; printf y; sleep 2) | script -q -c "stty rows 30 cols 110; kiri tui" /tmp/tui.out >/dev/null
echo "exit $?"
for word in Containers running Setup Quit; do printf '%s: %s\n' "$word" "$(grep -a -c "$word" /tmp/tui.out)"; done
