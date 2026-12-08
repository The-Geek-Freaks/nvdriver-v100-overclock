# GV100: voltage and clocks through the PMU, in the original's order

Status 2026-12-08 (build 11: the fork merged with nvdriver master of
7 December, nvdriver pull request #568, `v100_internal_vram_mb`). Evidence
classes as in `AGENTS.md`: [O] observed on the original driver, [H] executed
by `nvidia_rs` on hardware.

## What it does

A Tesla V100 leaves reset at 555 MHz on a 718.75 mV LOGIC rail. The original
driver raises both through the PMU firmware: it loads the PMU's PERF, PMGR,
VOLT, THERM and CLK object groups, reads the V/F curve the PMU evaluates from
them, and asks for a rail voltage and four NAFLL clocks. `nvidia_rs` used to
program the GPC NAFLL from the host instead and had to stay at 1290 MHz on the
boot rail (about 40 mV under the original's own curve point for 1290 MHz).

With a per-card seed installed, `nvidia_rs` now does what the original does:

1. compares nine fuse words with the seed (a seed is valid for one card only),
2. clears the 22 group windows of the PMU surface, uploads the seed, reads it back,
3. sends the original's start sequence (`gv100_pmu_stock::START`, 31 commands),
4. reads the voltage limits (PERF 0x0e) and the V/F curve (CLK class 5 status),
5. picks the lowest 6.25 mV grid point whose frequency reaches the target and
   changes the operating point: frequency controller off, VOLT sanity check,
   clock inject, VOLT set, frequency controller on,
6. repeats 4 and 5 on every runtime tick, because the curve moves with die
   temperature, and returns to the boot point before the PMU is unloaded.

A card without a seed behaves as before.

## Capturing seeds

On the card, under the original driver with persistence mode on:

    python3 tools/gv100_pmu_seed.py capture 0000:b3:00.0 0000-b3-00.0.bin

The tool maps BAR0 and BAR2 read-only through sysfs; it writes nothing to the
card and does not open `/dev/nvidia*`. Install the file as
`<firmware path>/nvidia-rs/pmu-seed/<dddd>-<bb>-<dd>.<f>.bin`.

Capture after a normal driver load. Two header bytes of the PERF class 0x1b
group and a few padding bytes of CLK class 2 differ between two initialisations
of the same card [O]; both variants were accepted by the PMU.

## Module parameters

| parameter | default | meaning |
|---|---|---|
| `v100_pmu_seed` | 1 | use a seed when one is installed |
| `v100_p0_gpc_ndiv` | 190 | GPC target in 7.5 MHz steps (204 = 1530 MHz), per-card map as before |
| `v100_p0_gpc_max_ndiv` | 204 | upper bound of the target on seeded cards, at most 233 |
| `v100_p0_rail_extra_uv` | 0 | rail voltage above the curve point, capped two grid steps under the PMU's ceiling |
| `v100_hbm_max_ndiv` | 82 | upper bound of `v100_hbm_ndiv` in 13.5 MHz steps (82 = 1107 MHz, the V100S factory clock), at most 85 |
| `v100_vf_period` | 1 | seconds between two readings of the curve (1 to 60) |
| `v100_vf_settle` | 1 | a new curve point is applied once it has been the plan this many readings in a row (1 to 60) |

The clock parameters are read on every tick, so they can be changed through
sysfs while a workload runs.

The HBM2 clock is independent of the PMU path: it is the PLL coefficient
nvdriver already programmed. `v100_hbm_max_ndiv` only lifts the bound that
used to be fixed at 82. On instability signals the driver steps back to 82
and then down its ladder, as before.

## The original's device numbers

`nvidia_rs` also registers char major 195 (`nvidia-frontend`: minor 255 is the
control node, minor N is GPU N) and a char major named `nvidia-uvm`. An open
is handed to the misc node of the same function. With nodes created under the
original's names (`mknod /dev/nvidiactl c 195 255`, `/dev/nvidia<N>`,
`/dev/nvidia-uvm` at the major `/proc/devices` shows) and two empty modules
named `nvidia` and `nvidia_uvm` for `/sys/module`, NVML, `nvidia-smi` and the
NVIDIA container toolkit work without bind mounts and existing containers
start unchanged. `contrib/unraid/nvrs-boot.sh` does all of it. Registration
of major 195 fails harmlessly while the original driver holds it.

## Results on hardware [H]

Eight V100-SXM2-32GB, VBIOS 88.00.80.00.01, kernel 6.18.38. The numbers of the
LLM service are in [BENCHMARK.md](BENCHMARK.md).

- All eight cards: start sequence accepted (status 0 throughout), followers at
  the original's dividers (193/183/189 at 1530 MHz), return to 718.75 mV /
  555 MHz on unload, PMU unload clean. At 1530 MHz the cards sat at 837.5 to
  868.75 mV; the original chose 837.5 to 868.75 mV on the same cards at
  similar temperature [O].
- Rail under LLM decode, lowest and highest of the eight cards: 731 to 756 mV
  at 1290 MHz, 788 to 813 at 1425, 838 to 869 at 1530, 869 to 906 at 1590,
  913 to 950 at 1650, 969 to 1025 at 1710. The PMU's ceiling reads
  1,068,750 uV on every card.
- At the top of the curve (target 233, 1747.5 MHz) the cards deliver 1716 to
  1740 MHz under load. The curve asks for more voltage as the die warms, the
  PMU stops at its ceiling, and the card runs the highest clock that voltage
  allows. Fans at full speed (6 K cooler) moved the slowest card from 1722 to
  1731 MHz.
- Under an FP16 GEMM load the GPC divider reads back 172 to 186 whatever the
  rail (856 to 1031 mV): the voltage-regime NAFLL lowers its own frequency.
  Under LLM decode it holds the target up to 1710 MHz.
- At the top of the curve the eight cards together made 10 to 20 rail and
  clock changes per 100 s of decode. With `v100_vf_period=5` and
  `v100_vf_settle=3` it was 4 to 7. Tokens per second did not differ (67.5
  against 67.0, four runs each), so both parameters default to 1. A new
  `v100_p0_gpc_ndiv` or `v100_p0_rail_extra_uv` is applied at once in any case.
- `nvidia_rs` unloaded and loaded again on all eight cards without the
  original in between (`contrib/unraid/nvrs-boot.sh reload`): 10 s, all PMUs
  accepted the sequence again.

### HBM2 past 1107 MHz

`v100_hbm_max_ndiv=83` (1120.5 MHz) locked on all eight cards and ran about
25 minutes of decode load without an error. Then one card counted about
30,900 uncorrectable (DED) and no correctable errors. The ECC poll raised the
instability epoch on every tick with a new count, and since the epoch is
shared, all eight cards stepped down the ladder to 877.5 MHz within seconds.

- The count kept rising slowly at 877.5 MHz until the model was reloaded:
  data written during the bad period was still being read.
- The FBPA counters survive a module reload. `nvidia-smi` shows that card's
  volatile uncorrected count until the machine restarts; a new session takes
  the value it finds as its baseline and does not back off on it.
- After a step-down, writing the same `v100_hbm_ndiv` again changes nothing.
  Write a different value, or reload the module.
- 82 (1107 MHz, the V100S factory clock) has not produced an error on any of
  the eight cards.

## What went wrong on the way

- Build 1 left out PERF 0x0d, taking it for a read. The PMU exits in the
  PERF 0x0e handler (PC 0x1bdc9) when the monitored equations were not defined
  first. The card needed a host restart before the original driver could
  initialise it again; `nvidia_rs` could not restart that PMU either.
- The original posts PERF 0x0a after a change in callback form (request flags
  3). `pmu_fbq` refuses that form before sending. The change is complete
  without it; the request builder is kept (`notify_request`).
- While `nvidia_rs` is loaded, block autoloading of the original
  (`install nvidia /bin/false` and the three siblings in modprobe.d): a
  monitoring exporter otherwise triggers `modprobe nvidia`, which fails on
  `/proc/driver/nvidia` and taints the kernel with a warning each time.

- Up to v0.2.0-v100.2 a change after which the rail read back below the
  request ended the following of that card for good. It happened twice within
  a day, each time by one grid step (requested 1,056,250 uV, read 1,050,000;
  requested 1,068,750, read 1,062,500), after changes every command of which
  the PMU had accepted: its frequency controller trims the rail either way.
  The two cards stayed on the point of that moment. The next morning the
  first request after an idle night ended in GPU page faults (`UVM replayable
  fault batch serviced: raw=36 mapped=0`), the service died, and on five
  cards the scrub channel could not be preempted any more, so that every
  allocation failed (`note 53430001 dead0002`) and the service could not load
  until the driver was reloaded. Whether the two frozen cards or the
  1740 MHz target caused the faults is not known. Since v0.2.0-v100.3 the
  band is four steps on both sides, a rail outside it is noted (`53560025`)
  and the curve keeps being followed, and a failed tick is sent again (three
  in a row end the following, `535600e1`).
- On 6 December the outage came back with v0.2.0-v100.3 at the 1710 MHz
  target, 21 hours after the driver had been loaded, and this time the kernel
  log shows the order. First `RM_ALLOC class=0x40 status=0x56`: an allocation
  of video memory refused with NOT_SUPPORTED. Enough pages were free, but not
  in one piece, and nvdriver v0.2.0 allocated video memory contiguously only;
  the cards were 93 to 97 % full. Five seconds later the page faults (Xid 31,
  `mapped=0`). One second after them the HBM2 clock went from 1107 to
  1053 MHz, because every fault that reached the RC recovery counted as a
  memory instability. When the service restarted, allocations failed with
  `status=0x65` on the stuck scrub channel. nvdriver changed both after
  v0.2.0: video memory may be non-contiguous
  ([#243](https://github.com/nvdriver/nvdriver/issues/243)), and only DRAM
  ECC errors, ECC Xids and a scrub timeout step the HBM2 clock down
  ([#260](https://github.com/nvdriver/nvdriver/issues/260)). The fork has
  both since its merge with nvdriver master of 7 December 2026 (build 9).
  How the night of 5 December began is not known; that log was gone.

## Open

- After both outages the scrub channel of the affected cards stayed stuck
  until `nvidia_rs` was reloaded (`contrib/unraid/keepwarm.sh` notices and
  reloads). Both times the HBM2 clock had been stepped down on a page fault
  right before; since build 9 a page fault no longer does that. Whether the
  scrub channel can still get stuck after a fault has not been seen either
  way, and build 9 has not yet run for days.
- The 1740 MHz target has run since 7 December 11:55 (builds 9, 10 and 11)
  without an outage: a day and a half on 8 December, not yet days.
- Power: the PMGR groups are loaded but the PMGR load command is not sent, so
  the PMU does not enforce a board power limit, and the PWR_DEVICE copy-out is
  not read, so `nvidia-smi` shows no power. nvdriver's own PMU power path
  (`v100_pmu_power`) and its PROM capture before the PMU start stay off on a
  card with a seed. At the wall the eight-card server drew 1460 W at 1530 MHz
  and about 2000 W at the top of the curve.
- Instability signals are counted per GPU, since build 9 by nvdriver's own
  code: a DRAM ECC error, an ECC Xid (48, 63, 64, 94, 95) or a scrub timeout
  steps that card's HBM2 clock down, other faults do not.
- PMGR function 4 and 2, PERFMON (unit 0x11), I2C/InfoROM (unit 0x0c) and the
  callback form of PERF 0x0a are not reproduced.
- The groups come from the original driver's memory, not from the VBIOS. The
  seed is the byte oracle for future VBIOS builders (`gv100_pmu_tables` already
  builds nine of the 22 groups).
