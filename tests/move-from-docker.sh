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
# `inspect` prints an empty line for a container that is not there.
status() { local s; if s=$("${@:2}" container inspect -f '{{.State.Status}}' "$1" 2>/dev/null); then echo "$s"; else echo absent; fi; }
in_docker() { status "$1" "${D[@]}"; }
in_piri() { status "$1" "${K[@]}"; }
volume_in_piri() { if "${K[@]}" volume inspect "$1" >/dev/null 2>&1; then echo present; else echo absent; fi; }

CONTAINERS=(mv-web mv-db mv-lone mv-bad mv-share-a mv-share-b mv-rm mv-cut mv-tmp mv-tag mv-other mv-vol mv-split-a mv-split-b mv-vpn mv-side mv-good mv-ill mv-int mv-kill mv-again mv-writer)
VOLUMES=(mv-data mv-bind mv-bad-data mv-shared mv-cut-data mv-mine mv-good-data mv-int-data mv-kill-data mv-again-data)
IMAGES=(mv-img:tag mv-img:other)
cleanup() {
  {
    "${D[@]}" rm -fv "${CONTAINERS[@]}"; "${D[@]}" volume rm -f "${VOLUMES[@]}"; "${D[@]}" network rm mv-net; "${D[@]}" rmi -f "${IMAGES[@]}"
    "${K[@]}" rm -fv "${CONTAINERS[@]}"; "${K[@]}" volume rm -f "${VOLUMES[@]}"; "${K[@]}" network rm mv-net; "${K[@]}" rmi -f "${IMAGES[@]}"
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
BAD='echo x >> /data/starts; [ -e /bad/only-in-docker ] && ! grep -q /docker/containers/ /proc/self/mountinfo && { echo "cannot run here" >&2; exit 7; }; exec sleep 6000'
"${RUN[@]}" --name mv-bad --restart always -v mv-bad-data:/data -v "$WORK/bad:/bad" "$IMG" sh -c "$BAD" >/dev/null
"${RUN[@]}" --name mv-share-a -v mv-shared:/s "$IMG" sleep 6000 >/dev/null
"${RUN[@]}" --name mv-share-b -v mv-shared:/s "$IMG" sleep 6000 >/dev/null
"${RUN[@]}" --rm --name mv-rm "$IMG" sleep 6000 >/dev/null
# Some with a volume that takes a moment to copy.
BIG=(mv-cut mv-int mv-kill mv-again)
for n in "${BIG[@]}"; do
  "${RUN[@]}" --name "$n" --restart on-failure:4 -v "$n-data:/d" "$IMG" \
    sh -c '[ -e /d/end ] || { dd if=/dev/zero of=/d/big bs=1M count=300 2>/dev/null; echo whole > /d/end; }; exec sleep 6000' >/dev/null
done
for n in "${BIG[@]}"; do
  for _ in $(seq 60); do [ "$("${D[@]}" exec "$n" cat /d/end 2>/dev/null)" = whole ] && break; sleep 1; done
done
# Moves one of them in the background, until its volume is being copied.
copying() {
  "$KIRI" import default --move --yes "$1" > "$WORK/$1.log" 2>&1 &
  MOVE=$!
  for _ in $(seq 600); do
    [ "$(volume_in_piri "$1-data")" = present ] && return
    kill -0 "$MOVE" 2>/dev/null || break
    sleep 0.05
  done
  echo "the move of $1 ended before its volume was copied:"; cat "$WORK/$1.log"
}
policy() { "${D[@]}" inspect -f '{{.HostConfig.RestartPolicy.Name}}:{{.HostConfig.RestartPolicy.MaximumRetryCount}}' "$1"; }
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

echo "== a group goes back whole"
mkdir "$WORK/ill" && touch "$WORK/ill/only-in-docker"
"${RUN[@]}" --name mv-good --label com.docker.compose.project=mvpair -v mv-good-data:/data "$IMG" sleep 6000 >/dev/null
"${RUN[@]}" --name mv-ill --label com.docker.compose.project=mvpair -v mv-good-data:/data -v "$WORK/ill:/bad" "$IMG" sh -c "$BAD" >/dev/null
out=$("$KIRI" import default --move --yes mv-good mv-ill 2>&1)
t group-says-who "mv-good: not moved: back in Docker, with mv-ill, which could not be moved" echo "$out"
t group-runs-in-docker "running running" echo "$(in_docker mv-good) $(in_docker mv-ill)"
t group-left-nothing "absent absent absent" echo "$(in_piri mv-good) $(in_piri mv-ill) $(volume_in_piri mv-good-data)"

echo "== what belongs together is not split"
for n in mv-split-a mv-split-b; do "${RUN[@]}" --name "$n" --label com.docker.compose.project=mvsplit "$IMG" sleep 6000 >/dev/null; done
t split-project-refused "mv-split-b runs in Docker Engine and is of the same Compose project, mvsplit: move both together" "$KIRI" import default --move --yes mv-split-a
"${RUN[@]}" --name mv-vpn "$IMG" sleep 6000 >/dev/null
"${RUN[@]}" --name mv-side --network container:mv-vpn "$IMG" sleep 6000 >/dev/null
t split-network-refused "mv-side runs in Docker Engine on its network: move both together" "$KIRI" import default --move --yes mv-vpn
t split-joining-refused "it uses the network of mv-vpn, which does not run in Piri" "$KIRI" import default --move --yes mv-side
t split-all-still-running "running running running running" echo "$(in_docker mv-split-a) $(in_docker mv-split-b) $(in_docker mv-vpn) $(in_docker mv-side)"
t network-both "mv-side: moved" "$KIRI" import default --move --yes mv-side mv-vpn
t network-joined-in-piri "$("${K[@]}" exec mv-vpn cat /sys/class/net/eth0/address 2>/dev/null || echo no-vpn)" "${K[@]}" exec mv-side cat /sys/class/net/eth0/address

echo "== Piri's own things are neither used nor lost"
"${K[@]}" run --rm -v mv-mine:/d "$IMG" sh -c 'echo mine > /d/whose' >/dev/null
"${RUN[@]}" --name mv-vol -v mv-mine:/d "$IMG" sh -c "echo docker > /d/whose; exec sleep 6000" >/dev/null
t own-volume-refused "Piri already has a volume mv-mine of its own" "$KIRI" import default --move --yes mv-vol
t own-volume-untouched mine "${K[@]}" run --rm -v mv-mine:/d "$IMG" cat /d/whose
t own-volume-still-running "running absent" echo "$(in_docker mv-vol) $(in_piri mv-vol)"
# A tag that names another image by now: the container keeps the one it has.
image_with() { "${D[@]}" run --name mv-tmp "$IMG" touch "/$1" && "${D[@]}" commit mv-tmp "$2" && "${D[@]}" rm mv-tmp; }
image_with old mv-img:tag >/dev/null
"${RUN[@]}" --name mv-tag mv-img:tag sleep 6000 >/dev/null
image_with new mv-img:tag >/dev/null
t moved-tag-moves "mv-tag: moved" "$KIRI" import default --move --yes mv-tag
t moved-tag-keeps-its-image "old only" "${K[@]}" exec mv-tag sh -c '[ -e /old ] && [ ! -e /new ] && echo old only'
image_with other mv-img:other >/dev/null
"${RUN[@]}" --name mv-other mv-img:other sleep 6000 >/dev/null
"${K[@]}" tag "$IMG" mv-img:other
t other-image-refused "Piri has another image by the name mv-img:other" "$KIRI" import default --move --yes mv-other
t other-image-still-running "running absent" echo "$(in_docker mv-other) $(in_piri mv-other)"

echo "== Ctrl-C, while a volume is copied"
copying mv-int
t int-one-move-at-a-time "another move is under way" "$KIRI" import default --move --yes mv-lone
kill -INT "$MOVE"; wait "$MOVE"
sed 's/^/    /' "$WORK/mv-int.log"
t int-says-so "mv-int: not moved: " cat "$WORK/mv-int.log"
t int-back "running absent absent" echo "$(in_docker mv-int) $(in_piri mv-int) $(volume_in_piri mv-int-data)"
t int-restart-policy on-failure:4 policy mv-int
t int-nothing-left "No move was cut off" "$KIRI" import --recover

echo "== started again in Docker, while its volume is copied"
copying mv-again
"${D[@]}" start mv-again >/dev/null
wait "$MOVE"
sed 's/^/    /' "$WORK/mv-again.log"
t again-not-in-both "running absent absent" echo "$(in_docker mv-again) $(in_piri mv-again) $(volume_in_piri mv-again-data)"
t again-restart-policy on-failure:4 policy mv-again

echo "== another container writes to the volume, while it is copied"
copying mv-again
"${D[@]}" run --name mv-writer -v mv-again-data:/d "$IMG" touch /d/late
wait "$MOVE"
t writer-is-seen "mv-writer was started in" cat "$WORK/mv-again.log"
t writer-back "running absent absent" echo "$(in_docker mv-again) $(in_piri mv-again) $(volume_in_piri mv-again-data)"

echo "== killed, while a volume is copied"
JOURNAL=${XDG_CONFIG_HOME:-$HOME/.config}/kiri/import-docker/move.json
copying mv-kill
kill -KILL "$MOVE"; wait "$MOVE" 2>/dev/null
t kill-is-down "exited no:0" echo "$(in_docker mv-kill) $(policy mv-kill)"
t kill-recovers "in Docker again as before: mv-kill" "$KIRI" import --recover
t kill-back "running absent absent" echo "$(in_docker mv-kill) $(in_piri mv-kill) $(volume_in_piri mv-kill-data)"
t kill-restart-policy on-failure:4 policy mv-kill
copying mv-kill
kill -KILL "$MOVE"; wait "$MOVE" 2>/dev/null
cp "$JOURNAL" "$WORK/move.json"
out=$("$KIRI" import default --move --yes mv-kill 2>&1)
t kill-next-move-recovers "An earlier move was cut off" echo "$out"
t kill-next-move-moves "mv-kill: moved" echo "$out"
t kill-whole "314572800 whole" "${K[@]}" exec mv-kill sh -c 'echo $(stat -c %s /d/big) $(cat /d/end)'
# As if it had been cut off once Piri had the container, and someone had then
# started it there: what it wrote since is nowhere else.
python3 - "$WORK/move.json" "$JOURNAL" "$("${K[@]}" inspect -f '{{.Id}}' mv-kill)" "$("${K[@]}" volume inspect -f '{{.CreatedAt}}' mv-kill-data)" <<'PY'
import json, sys
log = json.load(open(sys.argv[1]))
log["containers"] = [{"name": "mv-kill", "id": sys.argv[3]}]
log["volumes"] = [{"name": "mv-kill-data", "id": sys.argv[4]}]
json.dump(log, open(sys.argv[2], "w"))
PY
t used-since-is-said "mv-kill ran in Piri since, and stays there" "$KIRI" import --recover
t used-since-settled settled echo "$([ -e "$JOURNAL" ] || echo settled)"
t used-since-stays "running exited present" echo "$(in_piri mv-kill) $(in_docker mv-kill) $(volume_in_piri mv-kill-data)"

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
