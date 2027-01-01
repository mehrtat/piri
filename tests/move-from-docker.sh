#!/usr/bin/env bash
# `piri import --move` on a Linux host with a real Docker Engine beside Piri:
# what runs in Docker is stopped there, copied and run in Piri, and what Piri
# cannot run goes back to Docker, running.
#
#   sudo bash tests/move-from-docker.sh
#
# For a CI runner, where both engines are. Everything it makes is named mv-*
# and is removed again, in both. KIRI: the command under test (default kiri).
# KIRI_TEST_REGISTRY: where the image comes from.
set -uo pipefail
[ "${GITHUB_ACTIONS:-}" = true ] || [ "${MOVE_TEST_HERE:-}" = 1 ] || { echo "only for a CI runner: it stops and removes containers (MOVE_TEST_HERE=1 to run it here)" >&2; exit 1; }
KIRI=${KIRI:-kiri}
REG=${KIRI_TEST_REGISTRY:-public.ecr.aws/docker/library}
D=(docker --host unix:///var/run/docker.sock)
K=(docker --host unix:///run/kiri/docker.sock)
PASS=0 FAIL=0 FAILED=()
WORK=$(mktemp -d /tmp/mv-from-docker.XXXXXX)

# t NAME WANTED CMD...: the command's output has WANTED in it.
t() {
  local name=$1 want=$2 got
  shift 2
  got=$("$@" 2>&1)
  if [[ "$got" == *"$want"* ]]; then
    PASS=$((PASS + 1)); echo "ok   $name"
  else
    FAIL=$((FAIL + 1)); FAILED+=("$name"); printf 'FAIL %s\n  wanted: %s\n  got: %s\n' "$name" "$want" "$got"
  fi
}
in_docker() { "${D[@]}" inspect -f '{{.State.Status}}' "$1" 2>/dev/null || echo absent; }
in_piri() { "${K[@]}" inspect -f '{{.State.Status}}' "$1" 2>/dev/null || echo absent; }
volume_in_piri() { if "${K[@]}" volume inspect "$1" >/dev/null 2>&1; then echo present; else echo absent; fi; }

CONTAINERS=(mv-web mv-db mv-lone mv-bad mv-share-a mv-share-b mv-rm mv-cut)
VOLUMES=(mv-data mv-bind mv-bad-data mv-shared mv-cut-data)
cleanup() {
  {
    "${D[@]}" rm -fv "${CONTAINERS[@]}"; "${D[@]}" volume rm -f "${VOLUMES[@]}"; "${D[@]}" network rm mv-net
    "${K[@]}" rm -fv "${CONTAINERS[@]}"; "${K[@]}" volume rm -f "${VOLUMES[@]}"; "${K[@]}" network rm mv-net
  } >/dev/null 2>&1
}
cleanup
trap 'cleanup; rm -rf "$WORK"' EXIT

"${D[@]}" version >/dev/null 2>&1 || { echo "no Docker Engine answers here"; exit 1; }
"$KIRI" ps >/dev/null 2>&1 || { echo "no Piri answers here"; exit 1; }
IMG=
for r in "$REG" mirror.gcr.io/library; do
  "${D[@]}" pull -q "$r/alpine:3.22" >/dev/null 2>&1 && { IMG=$r/alpine:3.22; break; }
done
[ -n "$IMG" ] || { echo "could not pull alpine:3.22"; exit 1; }

# The person's own docker settings, to see that nothing touches them.
settings() { (cd "${DOCKER_CONFIG:-$HOME/.docker}" 2>/dev/null && find . -type f -not -path './buildx/*' -exec sha256sum {} + | sort); }
SETTINGS=$(settings)

# A shell as a container's first process ignores SIGTERM: do not wait for it.
RUN=("${D[@]}" run -d --stop-timeout 1)
# A Compose project by its labels: a database with a labelled volume and a
# file of its own outside it, and a web server that publishes a port, serves a
# volume that is a bind mount, and asks the database by name.
mkdir -p "$WORK/site" "$WORK/bad"
echo from-the-host > "$WORK/site/index.html"
cat > "$WORK/site/serve" <<'SH'
while read -r line; do [ "${#line}" -le 1 ] && break; done
printf 'HTTP/1.0 200 OK\r\n\r\n'
cat /www/index.html
SH
LAB=(--label com.docker.compose.project=mvshop)
"${D[@]}" network create mv-net >/dev/null
"${D[@]}" volume create "${LAB[@]}" --label com.docker.compose.volume=data mv-data >/dev/null
"${D[@]}" volume create --opt type=none --opt o=bind --opt device="$WORK/site" mv-bind >/dev/null
"${RUN[@]}" --name mv-db "${LAB[@]}" --network mv-net --network-alias database --restart always -v mv-data:/data "$IMG" \
  sh -c '[ -e /data/first ] || { date +%s%N > /data/first; echo written > /root/own; }; echo started >> /data/starts; exec nc -lk -p 5000 -e cat /data/first' >/dev/null
"${RUN[@]}" --name mv-web "${LAB[@]}" --network mv-net --restart unless-stopped -p 127.0.0.1:18099:80 -v mv-bind:/www -e GREETING=hello "$IMG" \
  nc -lk -p 80 -e sh /www/serve >/dev/null
"${D[@]}" create --name mv-lone "$IMG" sleep 600 >/dev/null
# It runs in Docker, and in Piri only once the file is gone: Docker's own files
# are mounted in a container of Docker's.
touch "$WORK/bad/only-in-docker"
"${RUN[@]}" --name mv-bad --restart always -v mv-bad-data:/data -v "$WORK/bad:/bad" "$IMG" \
  sh -c 'echo x >> /data/starts; [ -e /bad/only-in-docker ] && ! grep -q /docker/containers/ /proc/self/mountinfo && { echo "cannot run here" >&2; exit 7; }; exec sleep 6000' >/dev/null
"${RUN[@]}" --name mv-share-a -v mv-shared:/s "$IMG" sleep 6000 >/dev/null
"${RUN[@]}" --name mv-share-b -v mv-shared:/s "$IMG" sleep 6000 >/dev/null
"${RUN[@]}" --rm --name mv-rm "$IMG" sleep 6000 >/dev/null
"${RUN[@]}" --name mv-cut -v mv-cut-data:/d "$IMG" sh -c 'dd if=/dev/zero of=/d/big bs=1M count=300 2>/dev/null; echo whole > /d/end; exec sleep 6000' >/dev/null
for _ in $(seq 60); do [ "$("${D[@]}" exec mv-cut cat /d/end 2>/dev/null)" = whole ] && break; sleep 1; done
FIRST=$("${D[@]}" exec mv-db cat /data/first)
t setup-web-answers from-the-host curl -fsS --retry 5 --retry-all-errors --max-time 5 http://127.0.0.1:18099/
t setup-bad-runs running in_docker mv-bad

echo "== looking"
t list-names-docker "Docker Engine" "$KIRI" import --list
t list-has-the-containers mv-web "$KIRI" import default --list --containers
t move-asks-first "asks first" "$KIRI" import default --move mv-lone
t nothing-moved-unasked "created absent" echo "$(in_docker mv-lone) $(in_piri mv-lone)"

echo "== a Compose project"
out=$("$KIRI" import default --move --yes mv-web mv-db 2>&1); code=$?
echo "${out//$'\n'/$'\n    '}"
t project-exit-0 "code 0" echo "code $code"
t project-web-moved "mv-web: moved" echo "$out"
t project-in-piri "running running" echo "$(in_piri mv-db) $(in_piri mv-web)"
t project-stopped-in-docker "exited exited" echo "$(in_docker mv-db) $(in_docker mv-web)"
t project-docker-will-not-start-it "no no" echo "$("${D[@]}" inspect -f '{{.HostConfig.RestartPolicy.Name}}' mv-db mv-web | tr '\n' ' ')"
t project-keeps-restart-policy always "${K[@]}" inspect -f '{{.HostConfig.RestartPolicy.Name}}' mv-db
t volume-same-data "$FIRST" "${K[@]}" exec mv-db cat /data/first
t volume-two-starts "2 starts" echo "$("${K[@]}" exec mv-db sh -c 'wc -l < /data/starts') starts"
t own-files-came written "${K[@]}" exec mv-db cat /root/own
t volume-keeps-labels mvshop "${K[@]}" volume inspect -f '{{index .Labels "com.docker.compose.project"}}' mv-data
t bind-volume-is-the-same-mount "$WORK/site" "${K[@]}" volume inspect -f '{{.Options.device}}' mv-bind
t port-answers-from-piri from-the-host curl -fsS --retry 10 --retry-all-errors --max-time 5 http://127.0.0.1:18099/
echo changed-later > "$WORK/site/index.html"
t bind-volume-is-not-a-copy changed-later curl -fsS --retry 10 --retry-all-errors --max-time 5 http://127.0.0.1:18099/
t name-answers-on-the-network "$FIRST" "${K[@]}" exec mv-web sh -c 'nc -w 3 database 5000 </dev/null'
t environment-came hello "${K[@]}" exec mv-web printenv GREETING
t again-is-refused "already has a container of this name" "$KIRI" import default --move --yes mv-web
t again-left-it-running running in_piri mv-web

echo "== one that was stopped stays stopped"
t lone-moves "mv-lone: moved" "$KIRI" import default --move --yes mv-lone
t lone-not-started created in_piri mv-lone

echo "== one that Piri cannot run goes back"
out=$("$KIRI" import default --move --yes mv-bad 2>&1); code=$?
echo "${out//$'\n'/$'\n    '}"
t bad-exit-1 "code 1" echo "code $code"
t bad-says-why "cannot run here" echo "$out"
t bad-runs-in-docker running in_docker mv-bad
t bad-keeps-its-restart-policy always "${D[@]}" inspect -f '{{.HostConfig.RestartPolicy.Name}}' mv-bad
t bad-left-nothing "absent absent" echo "$(in_piri mv-bad) $(volume_in_piri mv-bad-data)"
rm "$WORK/bad/only-in-docker"
t bad-moves-when-it-can "mv-bad: moved" "$KIRI" import default --move --yes mv-bad
# Two starts in Docker and one in Piri; the failed try's are not among them.
t bad-has-dockers-latest-data "3 starts" echo "$("${K[@]}" exec mv-bad sh -c 'wc -l < /data/starts') starts"

echo "== what is not safe is refused, with nothing stopped"
t shared-volume-refused "mv-share-b runs in Docker Engine on the same volume mv-shared: move both together" "$KIRI" import default --move --yes mv-share-a
t shared-volume-still-running "running running" echo "$(in_docker mv-share-a) $(in_docker mv-share-b)"
t shared-volume-both "mv-share-b: moved" "$KIRI" import default --move --yes mv-share-a mv-share-b
t rm-container-refused "no way back" "$KIRI" import default --move --yes mv-rm
t rm-container-still-running running in_docker mv-rm
t unknown-container "no such container" "$KIRI" import default --move --yes mv-nobody

echo "== a connection that drops"
# In a terminal of its own, which goes away as the container is stopped.
python3 - "$KIRI" <<'PY'
import os, pty, sys
pid, fd = pty.fork()
if pid == 0:
    os.execvp(sys.argv[1], [sys.argv[1], "import", "default", "--move", "--yes", "mv-cut"])
seen = b""
while b"stopping it in Docker" not in seen:
    part = os.read(fd, 4096)
    if not part:
        sys.exit("it ended early: " + seen.decode())
    seen += part
os.close(fd)
PY
for _ in $(seq 120); do [ "$(in_piri mv-cut)" = running ] && break; sleep 1; done
t cut-moved-all-the-same "running exited" echo "$(in_piri mv-cut) $(in_docker mv-cut)"
t cut-whole "314572800 whole" "${K[@]}" exec mv-cut sh -c 'echo $(stat -c %s /d/big) $(cat /d/end)'

t docker-settings-untouched same echo "$([ "$SETTINGS" = "$(settings)" ] && echo same || diff <(echo "$SETTINGS") <(settings))"

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ] || { printf 'failed: %s\n' "${FAILED[*]}"; exit 1; }
