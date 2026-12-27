#!/bin/bash
# The README's line in WSL 2. A trial for its own branch.
set -euo pipefail
curl -fsSL https://github.com/mehrtat/piri/releases/latest/download/install.sh | sh
piri --version | grep -F 0.7.0
docker run --rm mirror.gcr.io/library/busybox echo in-42
docker compose version
script -qec "timeout 6 piri tui" /dev/null | tr -d '\0' | grep -aq "Containers" && echo "ok: piri tui"
echo PASS
