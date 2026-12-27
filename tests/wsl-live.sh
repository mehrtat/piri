#!/bin/bash
# The README's line in WSL 2, over the release before it. A trial for its own branch.
set -euo pipefail
R=https://github.com/mehrtat/piri/releases
curl -fsSL $R/download/v0.7.0/install.sh | sh -s -- --version 0.7.0
curl -fsSL $R/latest/download/install.sh | sh -s -- --yes
piri --version | grep -F 0.7.1
docker run --rm mirror.gcr.io/library/busybox echo in-42
docker compose version
piri update | grep -F "0.7.1 is up to date"
out=$(script -qec "timeout 8 piri tui" /dev/null | tr -d '\0' || true)
grep -aq "Containers" <<< "$out" && echo "ok: piri tui"
echo PASS
