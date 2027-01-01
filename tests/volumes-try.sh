#!/usr/bin/env bash
# A trial for its own branch.
set -uo pipefail
IMG=mirror.gcr.io/library/alpine:3.22
D="docker --host unix:///var/run/docker.sock" K="docker --host unix:///run/kiri/docker.sock"
piri --version; $D pull -q $IMG; $K pull -q $IMG
ONCE='[ -e /d/end ] || { dd if=/dev/urandom of=/d/big bs=1M count=300 2>/dev/null; echo whole > /d/end; }; exec sleep 6000'
ANEW='dd if=/dev/zero of=/d/big bs=1M count=300 2>/dev/null; echo whole > /d/end; exec sleep 6000'
bad=0
echo "== moved, and written only in Docker: the copy itself"
for i in $(seq 12); do
  $D run -d --stop-timeout 1 --name "c$i" -v "v$i:/d" $IMG sh -c "$ONCE" >/dev/null
  until [ "$($D exec "c$i" cat /d/end 2>/dev/null)" = whole ]; do sleep 0.3; done
  was=$($D exec "c$i" sh -c 'cd /d && sha256sum big end')
  piri import default --move --yes "c$i" >/dev/null 2>&1 || echo "c$i: the move failed"
  now=$($K exec "c$i" sh -c 'cd /d && sha256sum big end' 2>&1)
  if [ "$was" = "$now" ]; then echo "c$i same"; else bad=1; printf 'c%s DIFFERS\n%s\n%s\n' "$i" "$was" "$now"; fi
  $D rm -fv "c$i" >/dev/null; $D volume rm "v$i" >/dev/null; $K rm -fv "c$i" >/dev/null; $K volume rm "v$i" >/dev/null
done
echo "== no move at all: Piri's container writes the file anew, and someone reads"
$K run -d --name w -v w:/d $IMG sh -c "$ANEW" >/dev/null
until [ "$($K exec w cat /d/end 2>/dev/null)" = whole ]; do sleep 0.3; done
$K exec w sh -c 'while :; do dd if=/dev/zero of=/d/big bs=1M count=300 2>/dev/null; echo whole > /d/end; done' &
$K exec w sh -c 'n=0; e=0; t=$(date +%s); while [ $(( $(date +%s) - t )) -lt 60 ]; do n=$((n+1)); s=$(stat -c %s /d/big); c=$(cat /d/end); [ "$s" = 314572800 ] && [ -z "$c" ] && e=$((e+1)); done; echo "read $n times, empty beside a whole big file: $e"'
$K rm -fv w >/dev/null; $K volume rm w >/dev/null
exit $bad
