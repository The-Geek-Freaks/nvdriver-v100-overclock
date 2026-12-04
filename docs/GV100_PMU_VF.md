# GV100: voltage and clocks through the PMU, in the original's order

Status 2026-12-04, fork branch `price-llm`. Evidence classes as in `AGENTS.md`:
[O] observed on the original driver, [H] executed by `nvidia_rs` on hardware.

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

All three clock parameters are read on every tick, so they can be changed
through sysfs while a workload runs.

## Results on hardware [H]

Eight V100-SXM2-32GB, VBIOS 88.00.80.00.01, kernel 6.18.38, module
`nvidia_rs-stock-vf-4.ko`.

- Seven cards: start sequence accepted (status 0 throughout), 1530 MHz at
  831.25 to 862.5 mV per card, followers at the original's dividers
  (193/183/189), return to 718.75 mV / 555 MHz on unload, PMU unload clean.
  The original chose 837.5 to 868.75 mV on the same cards at similar temperature.
- One card, stepped live: 1290 MHz at 743.75 mV, 1425 at 800, 1530 at 850,
  1590 at 887.5, 1650 at 937.5, 1710 at 1000 mV. PyTorch correctness probes
  pass at each point. The PMU's ceiling read 1,068,750 uV.
- Under an FP16 GEMM load the GPC divider reads back 172 to 186 whatever the
  rail (856 to 1031 mV): the voltage-regime NAFLL lowers its own frequency.
  Throughput 87.9 it/s at a 1290 MHz target, 90.2 at 1530, 92.2 at 1710.
  The original measured 1529 to 1537 MHz effective under LLM decode [O].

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

## Open

- A full eight-card LLM benchmark against the original, then memory-clock steps.
- Power: the PMGR groups are loaded but the PMGR load command is not sent, so
  the PMU does not enforce a board power limit. Targets above 1530 MHz need a
  power reading first (CLK and PMGR status copy-outs are not read yet).
- PMGR function 4 and 2, PERFMON (unit 0x11), I2C/InfoROM (unit 0x0c) and the
  callback form of PERF 0x0a are not reproduced.
- The groups come from the original driver's memory, not from the VBIOS. The
  seed is the byte oracle for future VBIOS builders (`gv100_pmu_tables` already
  builds nine of the 22 groups).
