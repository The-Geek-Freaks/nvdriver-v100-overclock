#!/bin/bash
# numapin.sh [interval seconds]: keeps every vLLM worker of a pipeline-parallel service on the
# CPUs of the socket its cards hang on, from the moment the worker shows up.
#
# Why: the workers start without a CPU binding, so the socket on which their memory lands is chance
# per service start. That includes the host memory the workers pin through the driver (here 20.7 GiB
# of offloaded model weights, a memfd shared by the four workers of the second stage); once pinned
# it cannot be moved. With it on the socket of those cards the service measured 68.9 tok/s, with it
# on the other socket 64.4 to 65.5 (2026-12-07, see docs/BENCHMARK.md). A worker that runs on its
# cards' socket while it loads puts its memory there by itself (the kernel allocates on the node of
# the running CPU), without a hard memory binding that could fail when that socket is full.
# Binding the workers after the model has loaded gains nothing: the memory is pinned by then.
#
# The mapping below is this server's: stage PP0 = cards 0-3 = node 0, stage PP1 = cards 4-7 = node 1.
# Check yours with: cat /sys/bus/pci/devices/<bdf>/numa_node
#
# Start it from /boot/config/go before the service starts; log /var/log/numapin.log;
# stop with: pkill -f 'nvdriver/numapin[.]sh'
set -u
int=${1:-0.5}
LOG=/var/log/numapin.log
cpus_of_node() { cat /sys/devices/system/node/node$1/cpulist; }
N0=$(cpus_of_node 0); N1=$(cpus_of_node 1)
echo "$(date '+%F %T') numapin started: node0=$N0 node1=$N1 interval=${int}s" >> $LOG
while :; do
    for p in $(pgrep -f '^VLLM::Worker_PP[01]_TP[0-9]'); do
        name=$(tr '\0' ' ' < /proc/$p/cmdline 2>/dev/null | awk '{print $1}')
        case "$name" in *_PP0_*) want=$N0 ;; *_PP1_*) want=$N1 ;; *) continue ;; esac
        cur=$(taskset -pc "$p" 2>/dev/null | sed 's/.*: //')
        [ -n "$cur" ] && [ "$cur" != "$want" ] || continue
        if taskset -a -pc "$want" "$p" > /dev/null 2>&1; then
            echo "$(date '+%F %T') $name pid=$p $cur -> $want" >> $LOG
        fi
    done
    sleep "$int"
done
