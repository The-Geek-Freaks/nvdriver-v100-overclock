# Benchmark runs

Everything measured for this fork on 3, 4, 7 and 8 December 2026, on one machine:
eight Tesla V100-SXM2-32GB (VBIOS 88.00.80.00.01) in a Supermicro
SYS-4029GP-TVRT, kernel 6.18.38, NVIDIA userspace 580.173.02.

The workload is one LLM service spanning all eight cards (DeepSeek V4.1 Flash,
3-bit GGUF, tensor-parallel 4 x pipeline-parallel 2, speculative decoding with
a draft model, a vLLM build tuned for the V100). It was the same container
image for every run up to "Build 9 against build 8"; only the kernel driver and
the clocks changed. The sections after it say what else changed.

## Standard benchmark

Six streamed chat requests one after another: three prompts (a German essay, a
Python task, a planning task), two rounds, reasoning effort high, temperature
1, 1024 completion tokens each. The speed of a request is its completion
tokens per second after the first token; a run reports the mean and the median
of the six.

### Means of the runs that count

| Driver | Core / HBM2 clock (MHz) | Mean tok/s | vs. NVIDIA | Runs |
|---|---|---:|---:|---:|
| NVIDIA 580.173.02 | 1530 / 877.5 | 59.3 |  | 3 |
| nvidia_rs (this fork) | 1530 / 877.5 | 59.7 | +1 % | 6 |
| nvidia_rs (this fork) | 1530 / 1053 | 61.9 | +4 % | 1 |
| nvidia_rs (this fork) | 1590 / 999 | 61.9 | +4 % | 1 |
| nvidia_rs (this fork) | 1590 / 1053 | 63.3 | +7 % | 1 |
| nvidia_rs (this fork) | 1650 / 1053 | 65.1 | +10 % | 1 |
| nvidia_rs (this fork) | 1710 / 1053 | 66.2 | +12 % | 1 |
| nvidia_rs (this fork) | 1710 / 1107 | 65.6 | +11 % | 5 |
| nvidia_rs (this fork) | 1740 / 1080 | 67.6 | +14 % | 1 |
| nvidia_rs (this fork) | 1740 / 1107 | 67.1 | +13 % | 19 |
| nvidia_rs (this fork) | 1740 / 1120.5 | 65.3 | +10 % | 5 |

1740 MHz is the target at the top of the PMU's curve; the cards hold 1716 to
1740 MHz there. 1740 / 1120.5 later failed with uncorrectable ECC errors on one
card and is not a usable point.

Two runs at 1530 / 877.5 MHz from 16:23 and 16:25 are listed but not in the
means. They were taken a few minutes before that card began to count memory
errors, right after the service had come down from 1120.5 MHz, and came out
3 % lower than the six runs made after the driver and the model had been
loaded again.

### Every run

The six numbers are the requests in order (German, Python, planning, twice).

| Time | Driver | Core / HBM2 clock (MHz) | Mean | Median | Requests (tok/s) | Note |
|---|---|---|---:|---:|---|---|
| 12-03 14:13 | NVIDIA | 1530 / 877.5 | 59.17 | 62.00 | 50 61 68 49 63 64 |  |
| 12-04 12:52 | NVIDIA | 1530 / 877.5 | 59.35 | 61.64 | 47 62 62 51 65 70 |  |
| 12-04 13:19 | NVIDIA | 1530 / 877.5 | 59.30 | 62.35 | 48 60 65 51 64 67 |  |
| 12-04 14:42 | nvidia_rs | 1530 / 877.5 | 58.20 | 60.10 | 46 58 67 50 62 66 | warm-up |
| 12-04 14:44 | nvidia_rs | 1530 / 945 | 61.66 | 62.16 | 53 62 69 55 62 68 | warm-up |
| 12-04 14:46 | nvidia_rs | 1530 / 999 | 61.67 | 63.55 | 54 63 69 53 64 66 | warm-up |
| 12-04 14:48 | nvidia_rs | 1530 / 1053 | 61.86 | 64.26 | 53 63 68 54 65 68 |  |
| 12-04 14:50 | nvidia_rs | 1590 / 1053 | 63.29 | 65.11 | 53 66 70 56 64 70 |  |
| 12-04 14:52 | nvidia_rs | 1650 / 1053 | 65.07 | 67.26 | 55 67 73 56 67 71 |  |
| 12-04 14:54 | nvidia_rs | 1590 / 999 | 61.91 | 65.42 | 52 64 69 51 66 69 |  |
| 12-04 14:56 | nvidia_rs | 1710 / 1053 | 66.25 | 69.00 | 55 69 74 58 69 73 |  |
| 12-04 14:58 | nvidia_rs | 1710 / 1107 | 67.30 | 69.99 | 55 69 78 55 71 76 |  |
| 12-04 15:00 | nvidia_rs | 1710 / 1107 | 66.90 | 68.11 | 57 68 75 58 68 74 |  |
| 12-04 15:02 | nvidia_rs | 1740 / 1080 | 67.56 | 70.72 | 60 71 76 56 70 72 |  |
| 12-04 15:25 | nvidia_rs | 1710 / 1107 | 61.63 | 65.85 | 48 65 69 52 67 69 | warm-up |
| 12-04 15:27 | nvidia_rs | 1710 / 1107 | 64.17 | 66.04 | 56 66 71 54 66 72 | warm-up |
| 12-04 15:28 | nvidia_rs | 1710 / 1107 | 65.90 | 68.72 | 57 69 71 58 69 72 | warm-up |
| 12-04 15:31 | nvidia_rs | 1710 / 1107 | 64.10 | 67.50 | 54 67 71 53 68 72 |  |
| 12-04 15:32 | nvidia_rs | 1740 / 1107 | 67.02 | 69.53 | 60 69 73 59 72 70 |  |
| 12-04 15:34 | nvidia_rs | 1740 / 1120.5 | 64.96 | 67.27 | 57 65 75 54 70 69 |  |
| 12-04 15:36 | nvidia_rs | 1740 / 1120.5 | 66.72 | 69.50 | 55 69 73 60 70 73 |  |
| 12-04 15:38 | nvidia_rs | 1710 / 1107 | 65.70 | 67.67 | 59 69 70 57 66 72 |  |
| 12-04 15:40 | nvidia_rs | 1740 / 1120.5 | 64.17 | 68.08 | 54 68 74 53 68 68 |  |
| 12-04 15:42 | nvidia_rs | 1740 / 1107 | 65.55 | 68.76 | 54 69 71 56 69 75 |  |
| 12-04 15:44 | nvidia_rs | 1740 / 1120.5 | 64.92 | 66.94 | 55 67 72 54 67 74 |  |
| 12-04 15:46 | nvidia_rs | 1710 / 1107 | 63.91 | 66.65 | 55 66 71 53 67 71 |  |
| 12-04 15:47 | nvidia_rs | 1740 / 1120.5 | 65.59 | 69.12 | 57 69 71 54 69 73 |  |
| 12-04 16:23 | nvidia_rs | 1530 / 877.5 | 58.12 | 61.23 | 49 60 62 51 62 64 | minutes before the HBM2 errors |
| 12-04 16:25 | nvidia_rs | 1530 / 877.5 | 56.39 | 58.90 | 46 56 64 48 61 62 | minutes before the HBM2 errors |
| 12-04 16:56 | nvidia_rs | 1740 / 1107 | 65.01 | 67.69 | 50 65 74 57 70 73 | warm-up |
| 12-04 16:57 | nvidia_rs | 1740 / 1107 | 67.40 | 67.63 | 58 70 78 58 65 75 | warm-up |
| 12-04 16:59 | nvidia_rs | 1740 / 1107 | 65.10 | 67.96 | 59 71 69 54 67 71 | warm-up |
| 12-04 17:01 | nvidia_rs | 1740 / 1107 | 66.88 | 69.06 | 57 70 74 58 68 74 |  |
| 12-04 17:02 | nvidia_rs | 1740 / 1107 | 68.11 | 70.35 | 59 69 75 59 71 75 |  |
| 12-04 17:04 | nvidia_rs | 1740 / 1107 | 67.61 | 69.83 | 61 70 74 56 69 75 |  |
| 12-04 17:06 | nvidia_rs | 1740 / 1107 | 66.77 | 70.30 | 55 69 76 56 72 72 |  |
| 12-04 17:07 | nvidia_rs | 1740 / 1107 | 67.31 | 71.43 | 58 71 75 56 72 73 |  |
| 12-04 17:09 | nvidia_rs | 1740 / 1107 | 67.09 | 68.83 | 58 66 74 57 71 76 |  |
| 12-04 17:11 | nvidia_rs | 1740 / 1107 | 67.00 | 70.81 | 57 71 74 55 71 75 |  |
| 12-04 17:12 | nvidia_rs | 1740 / 1107 | 67.12 | 69.56 | 56 73 77 55 66 75 |  |
| 12-04 17:14 | nvidia_rs | 1740 / 1107 | 67.16 | 70.23 | 61 70 76 53 70 73 |  |
| 12-04 17:35 | nvidia_rs | 1740 / 1107 | 64.94 | 67.42 | 51 64 72 58 71 74 | warm-up |
| 12-04 17:36 | nvidia_rs | 1740 / 1107 | 67.67 | 68.22 | 59 68 74 59 68 77 | warm-up |
| 12-04 17:38 | nvidia_rs | 1740 / 1107 | 66.19 | 69.59 | 54 68 73 56 71 75 | warm-up |
| 12-04 17:40 | nvidia_rs | 1740 / 1107 | 67.13 | 69.26 | 60 69 75 57 69 72 |  |
| 12-04 17:41 | nvidia_rs | 1740 / 1107 | 66.56 | 68.38 | 55 66 75 57 71 75 | curve read every 5 s, settle 3 |
| 12-04 17:43 | nvidia_rs | 1740 / 1107 | 67.82 | 69.81 | 59 70 74 59 70 75 |  |
| 12-04 17:45 | nvidia_rs | 1740 / 1107 | 66.79 | 68.32 | 56 68 73 58 69 77 | curve read every 5 s, settle 3 |
| 12-04 17:47 | nvidia_rs | 1740 / 1107 | 68.13 | 70.23 | 60 71 74 60 69 75 |  |
| 12-04 17:48 | nvidia_rs | 1740 / 1107 | 67.24 | 70.77 | 57 70 75 56 72 75 | curve read every 5 s, settle 3 |
| 12-04 17:50 | nvidia_rs | 1740 / 1107 | 66.72 | 70.37 | 56 68 73 57 72 75 |  |
| 12-04 17:52 | nvidia_rs | 1740 / 1107 | 67.48 | 70.20 | 57 71 75 57 70 76 | curve read every 5 s, settle 3 |
| 12-04 17:54 | nvidia_rs | 1530 / 877.5 | 60.18 | 63.17 | 51 63 68 51 63 65 |  |
| 12-04 17:56 | nvidia_rs | 1530 / 877.5 | 59.46 | 62.30 | 50 63 65 49 62 68 | curve read every 5 s, settle 3 |
| 12-04 17:58 | nvidia_rs | 1530 / 877.5 | 59.47 | 63.04 | 51 63 67 49 64 63 |  |
| 12-04 18:00 | nvidia_rs | 1530 / 877.5 | 59.54 | 62.00 | 51 62 67 51 62 64 | curve read every 5 s, settle 3 |
| 12-04 18:02 | nvidia_rs | 1530 / 877.5 | 59.46 | 61.12 | 50 63 67 49 60 68 |  |
| 12-04 18:04 | nvidia_rs | 1530 / 877.5 | 60.32 | 61.29 | 50 64 69 55 59 66 | curve read every 5 s, settle 3 |

The first three runs after a model load are slower (61.6, 64.2, 65.9 tok/s at
the same clocks on 4 December) and are marked `warm-up`. They are not in the
means. The first fork series on 4 December changed the clock from run to run
while the service was still warming up, so its first runs are marked too.

## Repeatable probe

The standard benchmark samples at temperature 1, so two runs at the same
clocks differ by up to 3 tok/s. For the clock sweep the same service was
driven with three fixed prompts at temperature 0, 768 tokens each, two
rounds (six requests). Runs at the same clocks still differ by 1 to 3 tok/s,
so a single point on these curves is no more precise than that; the trend
over the whole range is. During each run a thread read, once per second and for each card, the
core clock divider the card really held, its rail voltage and its die
temperature from BAR0, and the server's own power meter. The numbers below
are from the second half of each run, when the cards are warm. The absolute
tok/s of this probe and of the standard benchmark are not comparable.

### Core clock, HBM2 at 1107 MHz

| Target | Clock held (mean of 8) | Slowest card | tok/s | Server power | Warmest card | Rail, lowest to highest card |
|---|---:|---:|---:|---:|---:|---|
| 1290 MHz | 1286 MHz | 1284 MHz | 55.7 | 1216 W | 49 °C | 731 to 756 mV |
| 1425 MHz | 1421 MHz | 1416 MHz | 59.2 | 1352 W | 51 °C | 788 to 813 mV |
| 1530 MHz | 1526 MHz | 1524 MHz | 61.1 | 1460 W | 52 °C | 838 to 869 mV |
| 1590 MHz | 1587 MHz | 1583 MHz | 61.1 | 1554 W | 54 °C | 869 to 906 mV |
| 1650 MHz | 1646 MHz | 1644 MHz | 63.3 | 1681 W | 56 °C | 913 to 950 mV |
| 1710 MHz | 1708 MHz | 1705 MHz | 63.7 | 1900 W | 58 °C | 969 to 1025 mV |
| 1732.5 MHz | 1722 MHz | 1714 MHz | 65.3 | 1986 W | 62 °C | 994 to 1069 mV |
| 1747.5 MHz | 1731 MHz | 1723 MHz | 65.2 | 2004 W | 61 °C | 1019 to 1069 mV |

### HBM2 clock, core at the top of the curve

| HBM2 clock | tok/s | Server power |
|---|---:|---:|
| 877.5 MHz | 61.8 | 2012 W |
| 1053 MHz | 64.3 | 2072 W |
| 1107 MHz | 65.2 | 2004 W |
| 1120.5 MHz | 65.3 | 2074 W |

1120.5 MHz later produced uncorrectable ECC errors on one card (see
[GV100_PMU_VF.md](GV100_PMU_VF.md#hbm2-past-1107-mhz)). The value above was
measured before that.

### Fork at the NVIDIA driver's clocks

With the same probe the fork ran 58.7 tok/s at 1530 / 877.5 MHz (1484 W).
The NVIDIA driver was not measured with this probe; the comparison between
the two drivers is the standard benchmark above (59.7 against 59.3 tok/s).

## Reading the curve less often

Standard benchmark, alternating run by run between the behaviour so far
(curve read every second, a new point applied at once) and
`v100_vf_period=5`, `v100_vf_settle=3`. "Changes" is the number of rail and
clock changes all eight cards made during the run.

| Clocks | Setting | Mean tok/s of the runs | Changes per run |
|---|---|---|---|
| 1740 / 1107 MHz | every second, at once | 67.1, 67.8, 68.1, 66.7 (mean 67.5) | 18, 10, 15, 20 |
| 1740 / 1107 MHz | every 5 s, settle 3 | 66.6, 66.8, 67.2, 67.5 (mean 67.0) | 6, 4, 4, 7 |
| 1530 / 877.5 MHz | every second, at once | 60.2, 59.5, 59.5 (mean 59.7) | 0, 0, 0 |
| 1530 / 877.5 MHz | every 5 s, settle 3 | 59.5, 59.5, 60.3 (mean 59.8) | 0, 0, 0 |

No difference in tokens per second. At 1530 MHz the curve point did not move
at all during the runs.

### Fans

Supermicro BMC fan mode, core target 1747.5 MHz, HBM2 at 1120.5 MHz:

| Fan mode | Warmest card | Slowest card | Mean of 8 | Server power | tok/s |
|---|---:|---:|---:|---:|---:|
| Optimal | 62 °C | 1722 MHz | 1730 MHz | 2101 W | 65.1 |
| Heavy IO | 62 °C | 1729 MHz | 1734 MHz | 2010 W | 64.5 |
| Full | 56 °C | 1731 MHz | 1736 MHz | 2436 W | 63.8 |

### Idle

Server power with the model loaded and no request running: 1045 W at a
1530 MHz core target, 1151 W at 1710 MHz, 1233 W at 1747.5 MHz.

## Build 9 against build 8

Build 9 is the fork merged with nvdriver master of 7 December 2026
(`cf955f97`); build 8 is the fork on nvdriver v0.2.0. Standard benchmark at
1710 / 1107 MHz on 7 December. For each row the driver was swapped with
`nvrs-boot.sh reload` and the model loaded again; the first three runs after
a load are left out as before.

| Build | Age of the service | Mean tok/s of the runs | Mean |
|---|---|---|---:|
| 8 | 23 hours after the model load | 65.9, 66.6, 67.2, 66.8, 67.0 | 66.7 |
| 9 | 10 to 20 minutes | 63.5, 62.7, 64.5, 63.4, 64.2 | 63.7 |
| 8 | 10 to 20 minutes | 63.5, 65.3, 63.9, 63.0, 64.4 | 64.0 |
| 9 | 10 to 20 minutes | 64.9, 64.3, 63.4, 64.0, 63.4 | 64.0 |

The two builds are equally fast. The 2.7 tok/s between the first row and the
others belong to the age of the service, not to the driver: build 8 loses
them as well when it is loaded again.

Four identical requests one after another (the warm-up prompt of
`keepwarm.sh`, temperature 0, 1024 tokens each) took 68.5 s with build 8 and
65.8 s and 67.5 s with build 9. Over those four requests the model's processes spent
199 s of CPU time in the kernel with build 8 and 214 s and 195 s with build 9,
and the host read 13 to 16 GB from disk with either build: minutes after a
load the service still fetches several GB per request from disk. That is the
likely reason for the slower young service; it was not measured on the
day-old one.

Most runs on this page were taken minutes after a load and compare with each
other. They do not compare with a service that has been up for a day.

## Build 10 against build 9

Build 10 is build 9 plus nvdriver pull request
[#568](https://github.com/nvdriver/nvdriver/pull/568), which was still open
upstream: system memory that CUDA asks to be cached by the GPU
(`GPU_CACHEABLE`, among it CUDA's semaphore pool) is mapped cacheable, and the
driver evicts the L2 when CUDA asks for it. Before, every semaphore operation
went over PCIe instead of into the card's L2.

- One CUDA graph node on one card: 1.044 µs with build 9, 0.783 µs with
  build 10.
- Standard benchmark at 1740 / 1107 MHz, the service 12 to 22 minutes after
  the model load, three warm-up runs left out, six runs each: build 10
  66.16 tok/s, build 9 65.70 (+0.7 %, about as large as the uncertainty).
  Our service spends long in each kernel, so it gains little; workloads with
  many small launches gain more (the pull request reports up to +12.7 % for
  token generation on a Pascal card).
- 248 short CUDA runs (62 of them killed mid-run), a memory checker over
  486 GiB and 1028 L2 evictions without an error; the service's answers were
  bit-identical to build 9's.

## Build 11 and the driver's own memory

Build 11 is build 10 plus the module parameter `v100_internal_vram_mb`: the
memory at the top of each V100 that the driver keeps for its own page tables,
channels and contexts. Builds up to 10 kept 512 MiB per card; `nvidia-smi`
shows it as `memory.reserved`. The driver allocates from that window downwards
and returns nothing until the module is loaded again.

What the window held on 8 December (`dmesg | grep 'bringup note 4957000'`):
15.0 MiB per card right after the module load, 16.3 MiB after one life of the
service (model load, eight benchmark runs, prompts of 13,500 and 63,000
tokens, shutdown). With `v100_internal_vram_mb=256` that leaves 192 MiB free in the
window, enough for about 150 service starts between two module loads.

| Build, reserve | Mean tok/s of the runs | Mean |
|---|---|---:|
| 10, 512 MiB | 77.0, 78.9, 80.9, 80.9, 79.1, 79.8 | 79.4 |
| 11, 256 MiB | 76.7, 79.3, 79.6, 79.7, 79.5, 78.9, 80.9, 80.0 | 79.3 |

Same speed, same answers: the first three greedy answers after the model
load had the same checksums with both builds. The 256 MiB go to CUDA: on the
four cards of the second pipeline stage, the fullest ones, the lowest free
memory during the 63,000-token prompt was 528 MiB with build 11 (sampled once
a second; not sampled with build 10).

We tried to turn the 256 MiB into speed: the service keeps three more of its
experts per layer on the cards instead of in host memory (61 instead of 64
of 384 offloaded). It ran correctly (all integrity checks passed) and gave
79.4 tok/s over five runs, no measurable gain, while the lowest free memory
during the long prompts fell to 248 MiB (264 MiB with 127,500 tokens). We
keep the memory as headroom instead.

## Where the rest of the gain came from

The runs in the two tables above are much faster than the ones further up.
That is not the driver: on 7 and 8 December the service and the host were
tuned while the driver changed little. Each step was measured against the
step before, with the same benchmark, with the service at a comparable age
(the gains do not add up exactly, because the age is never quite the same):

| Change | Before | After |
|---|---:|---:|
| Starting point, build 9, 1710 / 1107 MHz, 7 December morning | | 63.7 |
| ZFS ARC 25.6 GiB -> 48 GiB | 64.4 | 65.5 |
| Core clock step 228 -> 233 (1710 -> 1740 MHz target) | 63.7 | 64.4 |
| Build 9 -> build 10 | 65.7 | 66.2 |
| Workers bound to the socket of their cards while they load (`contrib/unraid/numapin.sh`) | 64.4 to 65.5 | 68.5 to 68.9 |
| Model file read in random 144-byte rows moved to a ZFS dataset with `recordsize=4K` | 68.5 | 71.3 |
| vLLM service: evicted expert chosen by a decaying use count instead of least recently used, 64 instead of 69 experts per layer offloaded | 71.7 | 77.8 |
| vLLM service: evicted experts written back to host memory while the last stage waits for the first, instead of inside the decode step | 77.8 | 79.4 |

The two service changes are in our vLLM build, not in this repository. The
first two host changes are specific to this service, which reads about 10 MiB
per token from a 103 GiB file and pins 20.7 GiB of offloaded weights in host
memory; with a different workload they may do nothing.

## What these numbers do not show

- One machine, one model, one day. Other workloads weigh core and memory
  clock differently.
- The server's power meter covers the whole machine: two CPUs, fans, eight
  cards. It was not calibrated against a wall meter.
- Power under the NVIDIA driver was not measured.
- No continuous load longer than about half an hour at one operating point.
- Stability over days. After 14 hours at the 1740 MHz target, mostly idle,
  the first request of the morning ended in GPU page faults and an outage
  (see [GV100_PMU_VF.md](GV100_PMU_VF.md#what-went-wrong-on-the-way)). The
  server then ran 1710 / 1107 MHz and went down the same way once more on
  6 December. Build 9 carries nvdriver's changes for what the kernel log
  showed that day. Since 7 December 11:55 the server runs the 1740 MHz target
  again, with builds 9, 10 and 11, without an outage so far; that is a day
  and a half, not days.
