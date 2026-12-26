#!/bin/bash
# one run: run.sh LABEL TREE BIN PAGES [strace]
set -u
label=$1 tree=$2 bin=$3 pages=$4 how=${5:-}
f=$(mktemp -u); export BUSY_PID_FILE=$f BUSY_PAGES=$pages BUSY_WINDOW=${BUSY_WINDOW:-60} BUSY_WARM=${BUSY_WARM:-30} SKEIN_TEST=1 SKEIN_HOME= SKEIN_FLEET_ROOT= DOCKER_HOST=unix:///dev/null/docker.sock SKEIN_BOX_DOCKER=/dev/null/docker
out=$RUNNER_TEMP/out/$label; mkdir -p $RUNNER_TEMP/out
if [ -z "$how" ]; then python3 $M/sample.py $f > $out.loops & else
 ( until [ -s "$f" ]; do sleep .05; done; exec sudo strace -f -Y -qq -e trace=%file,execve,connect,fsync,fdatasync,getdents64 -o $out.strace -p $(cat $f) ) & fi
s=$!
(cd $tree && timeout 900 $bin --exact busy::a_server_with_busy_boxes --nocapture) > $out.log 2>&1; rc=$?
[ -s $f ] || echo done > $f
( sleep 20; kill $s 2>/dev/null ) & wait $s
echo "=== $label rc=$rc pages=$pages"; grep -E '^(BUSY|PROBE) ' $out.log || tail -30 $out.log
[ -z "$how" ] && cat $out.loops || { sudo chmod a+r $out.strace; python3 $M/calls.py $out.strace 60; ls -la $out.strace; }
