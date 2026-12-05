# nvidia_rs on Unraid, in place of the NVIDIA driver

This directory holds what it takes to boot an Unraid server onto `nvidia_rs`
while the Nvidia driver plugin stays installed as the fallback. Containers
that were created for the NVIDIA runtime (`--gpus`, `--runtime=nvidia`) start
unchanged: `nvidia_rs` registers the original's device numbers (char major 195
and a major named `nvidia-uvm`), so `/dev/nvidiactl`, `/dev/nvidia<N>` and
`/dev/nvidia-uvm` are what the NVIDIA container tools expect, and `nvidia-smi`
works on the host.

Tested on Unraid with kernel 6.18.38, NVIDIA userspace 580.173.02 and eight
Tesla V100-SXM2-32GB. Nothing else has run this.

| file | purpose |
|---|---|
| `nvrs-boot.sh` | swaps the drivers at boot and puts the original back if anything fails |
| `nvrs.conf.example` | its settings |
| `placeholder/` | two empty modules named `nvidia` and `nvidia_uvm`; NVML looks for `/sys/module/nvidia` |
| `prepare-kernel-tree.sh` | makes a build tree for the Unraid kernel, which ships without headers |
| `keepwarm.sh` | keeps a model service loaded and warm, reloads the driver when the service cannot load |
| `keepwarm.conf.example` | its settings |

## Setup

1. **Kernel tree.** Run `prepare-kernel-tree.sh` as its header describes.
2. **Module.** Build in a container with a Rust toolchain (`rust-toolchain.toml`
   pins it) and the tree from step 1:

       KERNEL_SOURCES=/kernel KERNEL_OUTPUT=/kernel KERNEL_UNAME=$(uname -r) \
       KBUILD_MODPOST_WARN=1 make modules

   The tree has no `Module.symvers`. Compare the module's undefined symbols
   (`nm -u kernel-open/nvidia_rs.ko`) with the server's `/proc/kallsyms` before
   loading it; a symbol the kernel does not export fails at `insmod`.
3. **Placeholders.** In the same container:

       make -C /kernel M=$PWD/contrib/unraid/placeholder \
           NVIDIA_PLACEHOLDER_VERSION=580.173.02 KBUILD_MODPOST_WARN=1 modules

4. **Firmware.** Extract the signed GV100 firmware from NVIDIA's 580.178.04
   package with `tools/extract_gv100_firmware.py` (see the main README). It is
   NVIDIA's and is not part of this repository.
5. **Seeds.** Under the original driver, capture one PMU seed per card with
   `tools/gv100_pmu_seed.py` (see `docs/GV100_PMU_VF.md`). Without a seed a
   card stays at 1290 MHz.
6. **Install** on the flash drive:

       /boot/config/nvdriver/nvrs-boot.sh
       /boot/config/nvdriver/nvrs.conf
       /boot/config/nvdriver/nvidia_rs.ko
       /boot/config/nvdriver/placeholder/nvidia.ko
       /boot/config/nvdriver/placeholder/nvidia_uvm.ko
       /boot/config/nvdriver/fw/nvidia-rs/580.178.04/gv100.fw
       /boot/config/nvdriver/fw/nvidia-rs/pmu-seed/0000-1a-00.0.bin   (one per card)

7. **Try it** on the running server before touching `go`: stop the containers
   that use the GPUs, run `bash /boot/config/nvdriver/nvrs-boot.sh`, read
   `/var/log/nvrs-boot.log`, start the containers again.
8. **Boot.** Add to `/boot/config/go`, before the line that starts `emhttp`,
   so that neither the array nor Docker is up yet:

       /bin/bash /boot/config/nvdriver/nvrs-boot.sh & nvrs=$!
       for i in $(seq 420); do kill -0 $nvrs 2>/dev/null || break; sleep 1; done

   The loop bounds the wait: a driver that hangs must not keep the server from
   coming up.

## What the script checks

It leaves the original driver alone when the kernel is not the one the module
was built for, when the kernel has oopsed, when an NVIDIA task is blocked, when
the original does not see all GPUs or when a process has a GPU open. After the
swap it returns to the original (and runs `FALLBACK_CMD`) when a module does
not load, when `nvidia-smi` does not list all GPUs, when a PMU refused its
start sequence or when a card stays below `MIN_GPC_MHZ`.

A PMU that halts on a command it rejects is not usable by either driver until
the machine restarts. That is the one failure the fallback cannot undo; the
seed's fuse fingerprint is what keeps a wrong seed from reaching a card.

## Changing settings later

Clocks can be changed live through `/sys/module/nvidia_rs/parameters/`. To
make a change permanent, edit `MODULE_ARGS` in `nvrs.conf`. To apply a new
`nvrs.conf` or a new module without restarting the server, stop the containers
that use the GPUs and run

    bash /boot/config/nvdriver/nvrs-boot.sh reload

It unloads `nvidia_rs` and loads it again without the original driver in
between (10 s for eight cards here), with the same checks and the same
fallback as at boot.

## Keeping a service loaded

`keepwarm.sh` is a loop for one container that serves a model over an
OpenAI-compatible API. It starts the container when it is not running, sends
two long requests after every start (the first requests after a model load
are slower), and a short one every five minutes when nobody else has used the
service, which also shows within minutes that it still answers. When the
service restarts over and over, when GPU memory can no longer be allocated,
when it is up but does not answer, or when a card's voltage/clock following
has ended, it stops the GPU containers, runs `nvrs-boot.sh reload` and starts
them again, at most three times an hour.

Install `keepwarm.sh` and a `keepwarm.conf` next to `nvrs-boot.sh` and add to
`/boot/config/go`, after the line that starts `emhttp`:

    setsid /bin/bash /boot/config/nvdriver/keepwarm.sh run >/dev/null 2>&1 &

`keepwarm.sh status` shows what it saw last; its log is
`/var/log/keepwarm.log`. Before you stop the containers yourself:
`touch /var/run/keepwarm.hold`, and remove the file when you are done.

## Going back

Remove the two lines from `go`, or delete `nvrs.conf`: the script then does
nothing and the server boots on the original driver.
