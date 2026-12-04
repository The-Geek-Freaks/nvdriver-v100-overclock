#!/bin/bash
# Build tree for an Unraid kernel, made inside a gcc container.
#
# Unraid ships no kernel headers, but /usr/src/linux-<release> on the server
# holds its patches, its extra drivers and its .config. This script puts them
# on the kernel.org source of the same version and runs modules_prepare. The
# tree has no Module.symvers, so build nvidia_rs with KBUILD_MODPOST_WARN=1 and
# check the module's undefined symbols against the server's /proc/kallsyms.
#
# On the Unraid server (WORK is any directory on a pool, about 2 GB):
#
#   docker run --rm -v $WORK:/work -v /usr/src/linux-$(uname -r):/unraid-src:ro \
#       gcc:15 bash /work/prepare-kernel-tree.sh $(uname -r)
#
# Take the gcc image whose major version matches `cat /proc/version`.
# Result: /work/ktree-<release>, to be used as KERNEL_SOURCES and KERNEL_OUTPUT.
set -euo pipefail
KREL=${1:?kernel release, e.g. 6.18.38-Unraid}
KVER=${KREL%-Unraid}
W=/work
KT=$W/ktree-$KREL
[ -f "$KT/.prepared" ] && { echo "$KT is already prepared"; exit 0; }

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq bc flex bison libelf-dev libssl-dev xz-utils kmod python3 curl ca-certificates cpio patch >/dev/null

mkdir -p $W/dl
TB=$W/dl/linux-$KVER.tar.xz
BASE=https://cdn.kernel.org/pub/linux/kernel/v${KVER%%.*}.x
if [ ! -f "$TB" ]; then
    curl -fsSL -o "$TB.part" "$BASE/linux-$KVER.tar.xz"
    mv "$TB.part" "$TB"
fi
curl -fsSL -o $W/dl/sha256sums.asc "$BASE/sha256sums.asc"
want=$(awk -v f="linux-$KVER.tar.xz" '$2 == f { print $1 }' $W/dl/sha256sums.asc)
got=$(sha256sum "$TB" | awk '{ print $1 }')
[ -n "$want" ] && [ "$want" = "$got" ] || { echo "kernel tarball sha256 mismatch: $got, expected $want"; exit 3; }

rm -rf "$KT"; mkdir -p "$KT"
tar -xf "$TB" -C "$KT" --strip-components=1
cd "$KT"
for p in /unraid-src/*.patch; do
    [ -e "$p" ] || continue
    patch -p1 -N -s -i "$p" >/dev/null 2>&1 && echo "patch ok   $(basename "$p")" || echo "patch WARN $(basename "$p")"
done
[ -d /unraid-src/drivers ] && cp -r /unraid-src/drivers/. drivers/
if [ -f /unraid-src/.config ]; then cp /unraid-src/.config .config; else cp /unraid-src/config .config; fi
make -s olddefconfig
make -s -j"$(nproc)" modules_prepare
release=$(make -s kernelrelease)
[ "$release" = "$KREL" ] || { echo "tree builds $release, not $KREL"; exit 4; }
touch .prepared
echo "prepared $KT for $release"
