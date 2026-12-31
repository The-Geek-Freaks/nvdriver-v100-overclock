<p align="center">
  <img src="docs/img/hero.svg" alt="Tesla V100 at 1740 MHz: the card's own voltage control, past NVIDIA's clock limit" width="100%">
</p>

# nvdriver-v100-overclock

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Based on nvdriver master of 2026-12-07](https://img.shields.io/badge/based%20on-nvdriver%20master%202026--12--07-success.svg)](https://github.com/nvdriver/nvdriver)
[![GPU: Tesla V100](https://img.shields.io/badge/GPU-Tesla%20V100%20(GV100)-76b900.svg)](docs/GV100_PMU_VF.md)
[![Tested on 8x V100](https://img.shields.io/badge/tested%20on-8x%20V100--SXM2--32GB-informational.svg)](docs/BENCHMARK.md)

**11 to 13 % more LLM tokens per second on eight Tesla V100, compared with
NVIDIA's proprietary driver at the highest clocks it allows.** Same cards, same
model, same container. The only thing that changed is the kernel driver.

NVIDIA's driver stops a Tesla V100 at 1530 MHz core clock and 877.5 MHz memory
clock. The card's own power-management firmware (the PMU) knows a
voltage/frequency curve that goes further. This fork of
[nvdriver](https://github.com/nvdriver/nvdriver), the open-source Rust kernel
driver for NVIDIA GPUs, starts that firmware the way the original driver does
and then lets you choose any point on its curve: up to 1740 MHz core clock on
our cards, next to the 1107 MHz memory clock nvdriver already unlocks, with
the rail voltage set by the PMU's own curve and never above NVIDIA's own
voltage limit.

- **Drop-in.** `nvidia-smi`, CUDA, PyTorch, vLLM and Docker containers created
  with `--gpus` run unchanged.
- **Live.** Clocks are sysfs files. Change them while the model is serving.
- **Reversible.** Unload the module and the card is back at its boot state.
  On Unraid a failed start falls back to the NVIDIA driver by itself.

## Benchmark

![LLM decode speed on 8x Tesla V100](docs/img/llm-benchmark.svg)

Eight Tesla V100-SXM2-32GB (VBIOS 88.00.80.00.01) in one Supermicro
SYS-4029GP-TVRT, Unraid with kernel 6.18.38, NVIDIA userspace 580.173.02.
Workload: DeepSeek V4.1 Flash in 3-bit GGUF quantisation with a draft model
for speculative decoding, split over all eight cards by a vLLM build tuned for
the V100. One run is six streamed chat requests one after another (three
prompts, two rounds, reasoning effort high, temperature 1, 1024 completion
tokens each). Speed is completion tokens per second after the first token.

| Driver | Core / HBM2 clock | Mean tok/s | vs. NVIDIA | Runs |
|---|---|---:|---:|---:|
| NVIDIA 580.173.02 (proprietary) | 1530 / 877.5 MHz, its maximum | 59.3 |  | 3 |
| nvidia_rs (this fork) | 1530 / 877.5 MHz | 59.7 | +1 % | 6 |
| nvidia_rs (this fork) | 1650 / 1053 MHz | 65.1 | +10 % | 1 |
| nvidia_rs (this fork) | 1710 / 1107 MHz | 65.6 | +11 % | 5 |
| nvidia_rs (this fork) | **1740 / 1107 MHz** | **67.1** | **+13 %** | 19 |

How to read it:

- Single runs scatter by about 1.5 tok/s, because the requests sample at
  temperature 1. A row with one or two runs carries that uncertainty in full.
- The service is about 8 % slower for the first runs after a model load.
  Those runs are left out, for both drivers. It keeps gaining for hours
  after that (at 1710 / 1107 MHz: 64.0 tok/s ten minutes after a load, 66.7
  a day later, with the same driver), so compare runs of the same age only.
- No request failed and no ECC error (corrected or uncorrected) was counted
  on any card during the runs in the table. What happened after 14 hours at
  the top of the curve is under
  [Before you run this on your cards](#before-you-run-this-on-your-cards).
- Every run is listed in [docs/BENCHMARK.md](docs/BENCHMARK.md).

### Where the extra clock still pays off

![Tokens per second against core clock and HBM2 clock](docs/img/clock-scaling.svg)

Measured with a second probe (fixed prompts, temperature 0, six requests per
point). Single points still scatter by 1 to 3 tok/s; the trend is what counts:

- **Core clock** pays off steadily up to about 1710 MHz and less above it:
  the warmest cards reach NVIDIA's voltage ceiling there and hold 1722 to
  1731 MHz instead of 1740. The standard benchmark still has the top of the
  curve 1.5 tok/s ahead of 1710 MHz.
- **HBM2 clock**: the step from 877.5 to 1107 MHz was worth roughly 3 tok/s
  at the top core clock.
- **At NVIDIA's own clocks the two drivers are equally fast** (59.7 against
  59.3 tok/s in the standard benchmark). All of the gain comes from the
  clocks.

### What it costs

![Tokens per second against power at the wall](docs/img/power-cost.svg)

The whole server drew 1460 W under this load at 1530 MHz, 1900 W at 1710 MHz
and about 2000 W at the top of the curve. Voltage rises faster than clock up
there: the last 13 % of core clock cost about 37 % more power for about 7 %
more tokens. Idle, the difference is smaller (1045 W at 1530 MHz, 1233 W at
the top). If you pay for the power yourself, 1530 to 1650 MHz with the fast
memory clock is the efficient place to be. We ran the top of the curve for a
day, then 1710 / 1107 MHz after an outage (further down), and since
7 December the top of the curve again.

## How it works

![Rail voltage the PMU chose at each core clock](docs/img/vf-curve.svg)

A Tesla V100 leaves reset at 555 MHz on a 0.72 V rail. To go faster, clock
and voltage have to rise together, and the part that knows how much voltage a
given card needs at a given temperature is the PMU firmware on the card.

```mermaid
flowchart LR
    subgraph before["nvdriver"]
        direction LR
        H1["host driver"] -- "writes the clock divider itself" --> C1["core clock<br/>capped at 1290 MHz"]
        V1["rail stays at boot voltage"] -.- C1
    end
    subgraph now["this fork, like the NVIDIA driver"]
        direction LR
        S["per-card seed<br/>(22 object groups)"] --> H2["host driver"]
        H2 -- "start sequence, then<br/>voltage + clock requests" --> P["PMU firmware<br/>on the card"]
        P -- "V/F curve for this card<br/>at this temperature" --> H2
        P --> R["rail voltage"]
        P --> N["four clocks"]
    end
```

nvdriver programmed the core clock from the host and therefore had to stay at
1290 MHz on the boot voltage. This fork replays the original driver's PMU
start sequence, reads the curve the firmware evaluates, and asks the firmware
for a rail voltage and four clocks, again on every tick, because the curve
moves with die temperature. The NVIDIA driver does the same and then stops at
1530 MHz; the fork lets you continue to the end of the curve.

The full description, with the evidence for each step, is in
[docs/GV100_PMU_VF.md](docs/GV100_PMU_VF.md).

## What this fork adds to nvdriver

- **The PMU's own voltage and clock control** for GV100: 22 object groups, a
  31-command start sequence, the V/F curve read back from the firmware, and a
  clean return to the boot point on unload.
- **Per-card seeds.** The object groups are captured once per card from the
  original driver, read-only, with `tools/gv100_pmu_seed.py`. A seed carries
  the card's fuse fingerprint and is refused on any other card.
- **Clock targets past 1530 MHz.** `v100_p0_gpc_max_ndiv` opens the range up
  to the top of the PMU's curve.
- **An explicit HBM2 ceiling.** `v100_hbm_max_ndiv` makes clocks past the
  V100S factory clock of 1107 MHz a deliberate choice. We tried the next
  step: see the warning below before you do.
- **The original's device numbers.** `nvidia_rs` registers char major 195 and
  a major named `nvidia-uvm`, so `/dev/nvidiactl`, `/dev/nvidia0..N` and
  `/dev/nvidia-uvm` are accepted by NVML and the NVIDIA container toolkit. No
  bind mounts, no launcher, no changes to existing containers.
- **Unraid boot integration** with automatic return to the NVIDIA driver if
  anything fails, and a watchdog that keeps a model service loaded and warm
  and reloads the driver when it has to: [contrib/unraid](contrib/unraid/README.md).
- **Read-only tools** for the PMU: seed capture, check and diff, and a tracer
  for the PMU command queues of the original driver.
- **nvdriver pull request [#568](https://github.com/nvdriver/nvdriver/pull/568)
  ahead of upstream:** system memory that CUDA wants cached by the GPU (its
  semaphore pool among it) is mapped cacheable, and the L2 is evicted when
  CUDA asks. One CUDA graph node went from 1.044 to 0.783 µs on a V100; our
  LLM service gained 0.7 % ([docs/BENCHMARK.md](docs/BENCHMARK.md#build-10-against-build-9)).
- **A smaller driver reserve.** `v100_internal_vram_mb` sets how much memory
  at the top of each V100 the driver keeps for itself (512 MiB as before by
  default). Ours used 16 MiB of it; with 256 the other 256 MiB per card go
  to CUDA ([docs/BENCHMARK.md](docs/BENCHMARK.md#build-11-and-the-drivers-own-memory)).

Everything else is nvdriver, merged up to its master of 7 December 2026
(`cf955f97`): see [README.upstream.md](README.upstream.md) for the driver
itself, the supported GPUs and all other module parameters.

## Quick start (Tesla V100)

You need the NVIDIA driver installed once more, to capture the seeds.

1. **Build** the module for your kernel (Rust toolchain per
   `rust-toolchain.toml`, kernel headers):

       make modules

2. **Firmware.** Extract the signed GV100 firmware from NVIDIA's 580.178.04
   package. It is NVIDIA's and not part of this repository:

       sudo python3 tools/extract_gv100_firmware.py \
           --out /lib/firmware/nvidia-rs/580.178.04/gv100.fw

3. **Seeds.** With the NVIDIA driver loaded and persistence mode on
   (`nvidia-smi -pm 1`), once per card:

       sudo python3 tools/gv100_pmu_seed.py capture 0000:b3:00.0 0000-b3-00.0.bin
       sudo install -D 0000-b3-00.0.bin /lib/firmware/nvidia-rs/pmu-seed/0000-b3-00.0.bin

   The tool maps BAR0 and BAR2 read-only. It writes nothing to the card.

4. **Swap the drivers.** Stop everything that uses the GPUs, unload the NVIDIA
   modules, keep them from loading again, and load `nvidia_rs` at the NVIDIA
   driver's own clocks first:

       sudo rmmod nvidia_drm nvidia_modeset nvidia_uvm nvidia
       printf 'install nvidia /bin/false\ninstall nvidia_uvm /bin/false\n' | \
           sudo tee /etc/modprobe.d/zz-nvidia-rs.conf
       sudo insmod kernel-open/nvidia_rs.ko pci_target='*' runtime_engines=1 \
           driver_version=580.173.02 v100_p0_gpc_ndiv=204 v100_hbm_ndiv=65

   `driver_version` is the version of your NVIDIA userspace libraries. For
   `/dev/nvidia*` and `/sys/module/nvidia` follow
   [contrib/unraid/nvrs-boot.sh](contrib/unraid/nvrs-boot.sh); the steps are
   the same on any distribution.

5. **Check**, then raise the clocks while your workload runs:

       nvidia-smi --query-gpu=clocks.gr,clocks.mem,temperature.gpu --format=csv
       dmesg | grep 'GV100 PMU V/F active'

       P=/sys/module/nvidia_rs/parameters
       echo 228 | sudo tee $P/v100_p0_gpc_max_ndiv $P/v100_p0_gpc_ndiv   # 1710 MHz
       echo 82  | sudo tee $P/v100_hbm_ndiv                              # 1107 MHz

   The core clock moves in 7.5 MHz steps, the HBM2 clock in 13.5 MHz steps.

| Parameter | Default | Meaning |
|---|---|---|
| `v100_p0_gpc_ndiv` | 190 | core clock target (204 = 1530 MHz, 228 = 1710 MHz, 233 = top of the curve) |
| `v100_p0_gpc_max_ndiv` | 204 | upper bound for the target; raise it to go past 1530 MHz |
| `v100_p0_rail_extra_uv` | 0 | rail voltage above the curve point, capped under the PMU's limit |
| `v100_hbm_ndiv` | 0 | HBM2 clock target (0 = stock 877.5 MHz; opt-in: 65 = 877.5 MHz, 82 = 1107 MHz) |
| `v100_hbm_max_ndiv` | 82 | upper bound for the HBM2 target, at most 85 (1147.5 MHz) |
| `v100_internal_vram_mb` | 512 | MiB at the top of each V100's VRAM kept for the driver itself (192..1024, 0 = default; needs a module reload); the rest is the CUDA heap |
| `v100_vf_period` | 1 | seconds between two readings of the PMU's curve |
| `v100_vf_settle` | 1 | readings in a row before a new curve point is applied |
| `v100_pmu_seed` | 1 | use a card's seed when one is installed |

## Before you run this on your cards

- **The service went down twice overnight, and the clock is not what the log
  shows.** After 14 hours at the 1740 MHz target, the first request after an
  idle night ended in GPU page faults; the service went down and could not
  load again until the driver was reloaded. Two days later the same happened
  at 1710 MHz, and that time the kernel log had the order of events: an
  allocation of GPU memory was refused although enough was free (nvdriver
  v0.2.0 hands out video memory in one piece only, and the cards were 93 to
  97 % full), five seconds later came the page faults, and one second after
  them the driver took the fault for a memory error and stepped the HBM2
  clock down. nvdriver has changed both since
  ([#243](https://github.com/nvdriver/nvdriver/issues/243),
  [#260](https://github.com/nvdriver/nvdriver/issues/260)), and the fork has
  those changes with its merge of 7 December 2026. The log of the first
  night was gone before we looked, so we do not know that it began the same
  way. Since 7 December our server runs the 1740 MHz target again with the
  merged driver, without an outage so far; whether that holds takes more
  than the day and a half it has run. 1710 / 1107 MHz (+11 %), where the
  rail sits 40 to 100 mV under the PMU's ceiling, is the cautious choice. Do not
  use v0.2.0-v100.1 or .2: there a bug ended the voltage following of a card
  for good.
- **One failure costs a restart.** A PMU that receives a command it rejects
  halts, and then neither driver can use that card until the machine has been
  restarted. It happened once during development (a command was missing from
  the start sequence). The fuse fingerprint keeps a wrong seed away from a
  card, but treat the first load on a new card as an experiment.
- **No board power limit from the PMU.** The fork does not send the PMGR load
  command, so the firmware does not enforce a power cap, and `nvidia-smi`
  shows no power reading. Watch power at the wall or at the BMC.
- **Voltage stays inside NVIDIA's limit, and that limit is reached.** At the
  top of the curve the warmest cards sit on the PMU's ceiling of 1.06875 V
  and hold 1722 to 1731 MHz instead of 1740. The fork will not go above it.
- **HBM2 past 1107 MHz failed here.** At 1120.5 MHz one of our eight cards
  ran clean for about 25 minutes and then counted some 30,000 uncorrectable
  ECC errors. The driver stepped every card back to the stock clock (since
  v0.2.0-v100.3 only the card that reports the errors), and the model had to
  be reloaded. 1107 MHz, the V100S factory
  clock, ran without a single error. Watch the counters whatever you set:
  `nvidia-smi --query-gpu=ecc.errors.uncorrected.volatile.total --format=csv`.
- **Tested on one machine.** Eight V100-SXM2-32GB with one VBIOS, hours of
  load, not weeks. Other boards (PCIe V100, 16 GB, FHHL) have not run it.
  If you try one, please [tell us](../../issues/new?template=card-report.yml).
- **Known limitation: PCIe V100 (reported).** On a Tesla
  V100-PCIE-32GB the PMU start fails at PERF function 0x02 (VFE refresh,
  `NV_ERR_NOT_SUPPORTED`), so the V/F path does not start. The reporter also saw
  `nvidia_rs` stay loaded (`rmmod` answers "Module nvidia_rs is in use") until the
  host was power cycled. Reported on two V100-PCIE-32GB cards in a Dell Precision
  5820; not reproduced here. See [issue #2](https://github.com/The-Geek-Freaks/nvdriver-v100-overclock/issues/2).
  The only board this driver was actually run on is the eight-card V100-SXM2-32GB
  machine above.

## FAQ

**Can a Tesla V100 be overclocked under Linux at all?**
With NVIDIA's driver only up to its application-clock maximum of 1530 MHz core
and 877.5 MHz memory (`nvidia-smi -ac 877,1530`). Past that you need a driver
that talks to the PMU itself, which is what this fork does.

**Is that safe for the card?**
The voltage for every clock comes from the card's own firmware and stays under
the limit that firmware reports. Nothing here raises a voltage limit or
flashes anything. What remains is in
[Before you run this on your cards](#before-you-run-this-on-your-cards).

**Does it work with Docker, vLLM, llama.cpp, PyTorch?**
Yes. The fork presents the original driver's device nodes, so the NVIDIA
container toolkit and NVML accept it. Our production container was not
changed in any way.

**Do I still need NVIDIA's driver?**
The userspace libraries (CUDA, `nvidia-smi`), yes. The kernel module, only
once: to capture the seeds and to extract the firmware.

**How much faster will my workload be?**
It depends on what limits it. Core clock helps compute-bound work, HBM2 clock
helps memory-bound work. Our LLM service gained 11 to 13 %; the upstream
project measured up to 27 % on memory-bound kernels from the HBM2 clock alone
([README.upstream.md](README.upstream.md)).

**Does more cooling help?**
A little. The curve asks for more voltage as the die warms, so the warmest
cards reach the voltage ceiling first. Fans at full speed cooled ours by 6 °C
and gave the slowest card 9 MHz, for about 330 W more at the wall.

**Which cards are supported?**
The PMU path is for GV100: Tesla V100 (and by design V100S, Quadro GV100,
Titan V, CMP 100-210, untested). All other GPUs behave as in nvdriver.

**Unraid? Proxmox?**
Unraid is what we run; see [contrib/unraid](contrib/unraid/README.md). On
other hosts the steps are the same, we have not tested them.

## Credits and licence

This is a fork of [nvdriver](https://github.com/nvdriver/nvdriver) by Eric
Hartford and contributors, started from release v0.2.0 and merged up to their
master of 7 December 2026. All of the driver is their work; the V100 clock
research it builds on is credited in
[README.upstream.md](README.upstream.md). The fork's changes are MIT-licensed
like the original ([LICENSE](LICENSE)).

No NVIDIA firmware, driver binary or per-card seed is distributed here. You
extract the firmware from NVIDIA's own package and capture seeds from your own
cards. NVIDIA and Tesla are trademarks of NVIDIA Corporation; this project is
not affiliated with or endorsed by NVIDIA.

## Wer wir sind / who we are

[The Geek Freaks](https://thegeekfreaks.de) bauen und testen Hardware, Tuning
und Selfhosting-Projekte. Dieser Fork ist auf unserem eigenen 8-GPU-Server
entstanden, weil wir aus gebrauchten Tesla V100 das letzte Token pro Sekunde
holen wollten.

**Kurzfassung auf Deutsch:** Der NVIDIA-Treiber begrenzt eine Tesla V100 auf
1530 MHz Kerntakt und 877,5 MHz Speichertakt. Dieser Fork des quelloffenen
Rust-Treibers nvdriver nutzt die Spannungs- und Taktregelung der Karte selbst
und erreicht bis zu 1740 MHz Kerntakt bei 1107 MHz Speichertakt, ohne NVIDIAs
eigene Spannungsgrenze zu überschreiten. Auf acht V100 bringt das 11 bis 13 %
mehr Tokens pro Sekunde bei der LLM-Inferenz; im Dauerbetrieb fahren wir
1710 MHz. `nvidia-smi`, CUDA und bestehende
Docker-Container laufen unverändert weiter, auch unter Unraid.

If this is useful to you, a star helps other V100 owners find it.
More of our projects: <https://github.com/The-Geek-Freaks>
