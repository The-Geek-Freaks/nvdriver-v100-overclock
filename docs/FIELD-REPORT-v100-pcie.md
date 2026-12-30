# Field report: V100-PCIE-32GB with nvdriver-v100-overclock (2026-12-30)

**Cards:** 2× Tesla V100-PCIE-32GB (0000:17:00.0, 0000:65:00.0), 32 GB each, on a Dell Precision 5820, kernel 7.0.0-48-generic, NVIDIA userspace 580.196.07. Both cards were released cleanly from the stock nvidia driver and bound to a fresh build of this fork (`pci_target=0000:17:00.0,0000:65:00.0`, `driver_version=580.196.07`, per-card PMU seeds captured from the same cards). The 16 GB V100-SXM2 in the same host stayed on the stock driver and was not modified.

## Result: PMU V/F start fails on V100-PCIE-32GB

On both PCIe cards the stock-order PMU start sequence from `gv100_pmu_stock::START` is accepted through step index 28, then **PERF function 0x02 (VFE refresh) returns `0x56` (`NV_ERR_NOT_SUPPORTED`)**:

```
bringup note 564f0300 .. 564f031c = 00000000
bringup note 564f031d = 80000056   # PERF 0x02 with the observed 0x14-byte request
bringup note 535600e0 = 00000056   # stock_vf_begin failed
```

This reproduces after an explicit PCI function reset on both cards.

## What happens if PERF 0x02 is skipped

Skipping the PERF 0x02 step (`START` length 33 -> 32) lets the remaining start commands succeed and the rail query return the expected boot point:

```
bringup note 564f0120 = 00000000
bringup note 53560028 = 000af79e   # 718,750 uV LOGIC rail (matches boot PWM)
bringup note 5356002a = 00175890   # target 1530 MHz
bringup note 535600e0 = 0000001f   # stock_vf_begin still fails (INVALID_ARGUMENT)
```

Both V/F read commands returned status 0 (no `stock_vf_read` error notes), so the `INVALID_ARGUMENT` comes from `parse_limits` or `VfSelect::finish`. The V/F curve is almost certainly not populated when VFE refresh is skipped. PERF 0x02 appears to be required to refresh the VFE curve, but the PCIe V100 PMU rejects the SXM2 request shape.

## Also observed: module reference leak on unload

After a namespace client exited while `nvidia_rs` was bound to a PCIe card:

```
nvidia_rs 0000:65:00.0: nvidia_rs: a DMA context was dropped open with 2
allocations; its memory and its device reference are kept
```

`/sys/module/nvidia_rs/refcnt` stayed 2 and `rmmod nvidia_rs` failed (`Module nvidia_rs is in use`) with no open `/dev/nvidia-rs*` descriptors and no bound PCI devices, leaving the card unusable until a host power cycle.

## Suggestion

Capture the stock 580.196.07 PMU sequence on a V100-PCIE-32GB when it initializes (the SXM2 `START` array does not apply verbatim to this VBIOS), or add a PCIe-specific VFE refresh request/fallback. Until then, this fork does not overclock V100-PCIE-32GB cards with the tested VBIOS/driver.
