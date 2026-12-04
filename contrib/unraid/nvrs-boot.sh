#!/bin/bash
# Unraid: replace the original NVIDIA driver with nvidia_rs at boot.
#
# Call it from /boot/config/go before emhttp starts, so that neither the array
# nor Docker is up and nothing can open a GPU halfway through:
#
#   /bin/bash /boot/config/nvdriver/nvrs-boot.sh & nvrs=$!
#   for i in $(seq 420); do kill -0 $nvrs 2>/dev/null || break; sleep 1; done
#
# (A loop instead of a plain call: a driver that hangs must not keep the server
# from coming up.) By then the Nvidia driver plugin has loaded the original
# modules. They stay installed, and every failure below puts them back, so the
# worst case is the system as it was before. Everything changed here lives in
# RAM; the persistent pieces are this directory and those two lines.
#
#   nvrs-boot.sh reload     with nvidia_rs already running and no GPU in use:
#                           unload it and load it again (new nvrs.conf or module)
#
#   nvidia_rs.ko            built for exactly this kernel
#   placeholder/nvidia{,_uvm}.ko  empty modules (NVML looks for /sys/module/nvidia)
#   fw/                     firmware search path: nvidia-rs/<ver>/gv100.fw,
#                           nvidia-rs/pmu-seed/<dddd>-<bb>-<dd>.<f>.bin
#   nvrs.conf               KREL        kernel release the module was built for
#                           GPUS        number of GPUs that must come up
#                           MODULE_ARGS parameters for nvidia_rs.ko
#                           MIN_GPC_MHZ optional: every GPU must report at least
#                                       this core clock, else the original returns
#                           FALLBACK_CMD optional: run once the original is back
#                                       (its clock and power settings)
set -u
D=/boot/config/nvdriver
LOG=/var/log/nvrs-boot.log
exec >>"$LOG" 2>&1
echo "== nvrs-boot $(date -Is) kernel=$(uname -r)"
[ -r "$D/nvrs.conf" ] || { echo "no nvrs.conf: original driver stays"; exit 0; }
. "$D/nvrs.conf"
BLOCK=/etc/modprobe.d/zz-nvidia-rs.conf
NCC=/etc/nvidia-container-runtime/config.toml
FWPARAM=/sys/module/firmware_class/parameters/path
fw_before=$(tr -d '\n' < $FWPARAM)
started=$SECONDS
mode=${1:-boot}

nodes_off() {
    rm -f /dev/nvidiactl /dev/nvidia[0-9]* /dev/nvidia-uvm /dev/nvidia-uvm-tools
}

# The original registers a PCI driver; the placeholder of the same name does not.
original_loaded() { [ -e /sys/module/nvidia/drivers/pci:nvidia ]; }

gpu_user() {
    for p in /proc/[0-9]*; do
        if ls -l "$p/fd" 2>/dev/null | grep -q ' -> /dev/nvidia'; then
            echo "${p#/proc/} ($(cat "$p/comm" 2>/dev/null))"
            return 0
        fi
    done
    return 1
}

unload_rs() {
    [ -d /sys/module/nvidia_rs ] || return 0
    for d in /sys/bus/pci/drivers/nvidia_rs/0000:*; do
        [ -e "$d" ] && printf %s "${d##*/}" > /sys/bus/pci/drivers/nvidia_rs/unbind
    done
    for i in $(seq 60); do [ "$(cat /sys/module/nvidia_rs/refcnt 2>/dev/null || echo 0)" = 0 ] && break; sleep 1; done
    rmmod nvidia_rs
}

original() {
    echo "FALLBACK after $((SECONDS - started)) s: $*"
    nodes_off
    if ! original_loaded; then
        for m in nvidia_uvm nvidia; do [ -d /sys/module/$m ] && rmmod $m; done
    fi
    unload_rs
    rm -f "$BLOCK"
    sed -i 's/^load-kmods = false/load-kmods = true/' "$NCC" 2>/dev/null
    if [ -n "$fw_before" ]; then printf %s "$fw_before" > $FWPARAM; else printf '\0' > $FWPARAM; fi
    modprobe nvidia && modprobe nvidia_uvm
    modprobe nvidia_modeset 2>/dev/null && modprobe nvidia_drm 2>/dev/null
    echo "original driver back: $(timeout 120 nvidia-smi -L 2>/dev/null | grep -c '^GPU') GPUs"
    [ -n "${FALLBACK_CMD:-}" ] && { timeout 300 $FALLBACK_CMD; echo "fallback command rc=$?"; }
    exit 1
}

[ "$(uname -r)" = "$KREL" ] || { echo "kernel is not $KREL: nothing changed"; exit 0; }
[ -r "$D/nvidia_rs.ko" ] || { echo "no module: nothing changed"; exit 0; }
[ "$(modinfo -F vermagic "$D/nvidia_rs.ko" | cut -d' ' -f1)" = "$KREL" ] || { echo "module vermagic mismatch: nothing changed"; exit 0; }
if [ $(($(cat /proc/sys/kernel/tainted) & 128)) -ne 0 ]; then echo "kernel has oopsed: not touching the driver"; exit 0; fi

block_original() {
    printf 'install nvidia /bin/false\ninstall nvidia_uvm /bin/false\ninstall nvidia_modeset /bin/false\ninstall nvidia_drm /bin/false\n' > "$BLOCK"
    sed -i 's/^load-kmods = true/load-kmods = false/' "$NCC" 2>/dev/null
}

if [ "$mode" = reload ]; then
    # nvidia_rs unloaded and loaded again, to apply a changed nvrs.conf or module.
    [ -d /sys/module/nvidia_rs ] || { echo "reload: nvidia_rs is not loaded"; exit 1; }
    user=$(gpu_user) && { echo "reload: GPU in use by $user"; exit 1; }
    nodes_off
    for m in nvidia_uvm nvidia; do [ -d /sys/module/$m ] && rmmod $m; done
    unload_rs || { echo "reload: nvidia_rs did not unload"; exit 1; }
    block_original
else
    [ -d /sys/module/nvidia_rs ] && { echo "nvidia_rs is already loaded (nvrs-boot.sh reload loads it again)"; exit 0; }
    if ps -eo stat,comm | grep -qE '^D.*(nv_open_q|nvidia)'; then echo "blocked NVIDIA task: not touching the driver"; exit 0; fi
    # The swap was only ever run on cards the original driver had brought up first.
    original_loaded || { echo "original driver is not loaded: nothing to replace"; exit 0; }
    seen=$(timeout 120 nvidia-smi -L 2>/dev/null | grep -c '^GPU')
    [ "$seen" = "$GPUS" ] || { echo "original driver sees $seen of $GPUS GPUs: it stays"; exit 0; }
    user=$(gpu_user) && { echo "GPU in use by $user: original driver stays"; exit 0; }
    block_original
    for m in nvidia_drm nvidia_modeset nvidia_uvm nvidia; do
        [ -d /sys/module/$m ] && { rmmod $m || original "rmmod $m"; }
    done
fi
printf %s "$D/fw" > $FWPARAM
echo "nvrs-boot: loading nvidia_rs ($$)" > /dev/kmsg
set -f  # MODULE_ARGS may hold pci_target=*
# shellcheck disable=SC2086
insmod "$D/nvidia_rs.ko" $MODULE_ARGS
loaded=$?
set +f
[ "$loaded" = 0 ] || original "insmod nvidia_rs"
insmod "$D/placeholder/nvidia.ko" && insmod "$D/placeholder/nvidia_uvm.ko" || original "placeholder modules"
grep -q '^195 nvidia-frontend' /proc/devices || original "major 195 not registered"
uvm=$(awk '$2 == "nvidia-uvm" { print $1 }' /proc/devices)
[ -n "$uvm" ] || original "no nvidia-uvm major"
nodes_off
mknod -m 666 /dev/nvidiactl c 195 255
for i in $(seq 0 $((GPUS - 1))); do mknod -m 666 /dev/nvidia$i c 195 $i; done
mknod -m 666 /dev/nvidia-uvm c "$uvm" 0
mknod -m 666 /dev/nvidia-uvm-tools c "$uvm" 1

# The first open brings every GPU up, including the PMU's voltage/clock control.
seen=$(timeout 240 nvidia-smi -L 2>/dev/null | grep -c '^GPU')
[ "$seen" = "$GPUS" ] || original "nvidia_rs shows $seen of $GPUS GPUs"
if dmesg | sed -n "/nvrs-boot: loading nvidia_rs ($$)/,\$p" | grep -qE 'bringup note (504d0063|535600e[01]) '; then
    original "a PMU refused its start sequence"
fi
# The PMU moves each card to its operating point within a few seconds.
slow=0
for try in $(seq 12); do
    clocks=$(timeout 60 nvidia-smi --query-gpu=clocks.gr,clocks.mem --format=csv,noheader,nounits)
    [ -n "${MIN_GPC_MHZ:-}" ] || break
    slow=$(printf '%s\n' "$clocks" | awk -F', ' -v min="$MIN_GPC_MHZ" '$1 + 0 < min' | wc -l)
    [ "$slow" = 0 ] && break
    sleep 5
done
[ "$slow" = 0 ] || original "$slow GPUs below $MIN_GPC_MHZ MHz after $try tries: $(printf '%s' "$clocks" | tr '\n' ';')"
echo "nvidia_rs active ($mode) after $((SECONDS - started)) s: $seen GPUs, core/memory MHz: $(printf '%s' "$clocks" | sort | uniq -c | tr -s ' ' | tr '\n' ';')"
