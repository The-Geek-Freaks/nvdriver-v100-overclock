//! GV100 VBIOS CLK_DOMAIN table parser, CPU-only. This is not a PMU wire emitter.
//! Format: NVIDIA nvgpu l4t-r31.1 `clk_domain.c` and `bios.h`, commit
//! 302165ad4b9becb6b80e0880afb39e8433cde1a0. B3 ROM table is version 0x10,
//! header 7, entry 9, HAL 3. Firmware wire ABI and CLK_PROG remain separate.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DomainKind {
    Fixed {
        freq_mhz: u16,
    },
    Master {
        first: u8,
        last: u8,
        delta_min: i16,
        delta_max: i16,
    },
    Slave {
        first: u8,
        last: u8,
        master: u8,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Domain {
    pub kind: DomainKind,
    pub noise_aware_capable: bool,
    pub noise_unaware_order: u8,
    pub noise_aware_order: Option<u8>,
    pub force_noise_unaware: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockTable {
    pub sampling_ms: u16,
    pub domains: [Domain; 10],
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    let x = b.get(i..i.checked_add(2)?)?;
    Some(u16::from_le_bytes([x[0], x[1]]))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    let x = b.get(i..i.checked_add(4)?)?;
    Some(u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

impl ClockTable {
    /// `bit` points to the BIT header, base/expansion are derived from ROM image
    /// descriptors. Reject unknown token/table versions, HAL and topologies.
    pub fn parse(rom: &[u8], bit: usize, base: u32, expansion: u32) -> Option<Self> {
        if rom.get(bit..bit.checked_add(6)?)? != b"\xff\xb8BIT\0" {
            return None;
        }
        let hs = usize::from(*rom.get(bit.checked_add(8)?)?);
        let ts = usize::from(*rom.get(bit.checked_add(9)?)?);
        let n = usize::from(*rom.get(bit.checked_add(10)?)?);
        if hs < 12 || !(6..=7).contains(&ts) {
            return None;
        }
        let mut table = None;
        for i in 0..n {
            let t = bit.checked_add(hs)?.checked_add(i.checked_mul(ts)?)?;
            if *rom.get(t)? != b'C' {
                continue;
            }
            if *rom.get(t.checked_add(1)?)? != 2 || u16_at(rom, t.checked_add(2)?)? < 12 {
                return None;
            }
            if table.is_some() {
                return None;
            }
            let ptr = usize::from(u16_at(rom, t.checked_add(4)?)?);
            let raw = u32_at(rom, ptr.checked_add(8)?)?;
            if raw == 0 {
                return None;
            }
            table = Some(if raw > base {
                raw.checked_add(expansion)?
            } else {
                raw
            } as usize);
        }
        let p = table?;
        if *rom.get(p)? != 0x10 {
            return None;
        }
        let hdr = usize::from(*rom.get(p.checked_add(1)?)?);
        let stride = usize::from(*rom.get(p.checked_add(2)?)?);
        let count = usize::from(*rom.get(p.checked_add(3)?)?);
        if hdr < 7 || stride < 9 || count != 10 || *rom.get(p.checked_add(4)?)? != 3 {
            return None;
        }
        let sampling_ms = u16_at(rom, p.checked_add(5)?)?;
        let aware = [
            true, true, false, true, false, true, false, false, false, true,
        ];
        let mut domains = [Domain {
            kind: DomainKind::Fixed { freq_mhz: 0 },
            noise_aware_capable: false,
            noise_unaware_order: 0,
            noise_aware_order: None,
            force_noise_unaware: false,
        }; 10];
        for (i, d) in domains.iter_mut().enumerate() {
            let e = p.checked_add(hdr)?.checked_add(i.checked_mul(stride)?)?;
            let flags = *rom.get(e)?;
            let p0 = u16_at(rom, e.checked_add(1)?)?;
            let p1 = u32_at(rom, e.checked_add(3)?)?;
            let p2 = u16_at(rom, e.checked_add(7)?)?;
            let first = p0 as u8;
            let last = (p0 >> 8) as u8;
            let kind = match flags & 0x1f {
                0 => DomainKind::Fixed {
                    freq_mhz: p1 as u16,
                },
                1 if first <= last => DomainKind::Master {
                    first,
                    last,
                    delta_min: p1 as u16 as i16,
                    delta_max: (p1 >> 16) as u16 as i16,
                },
                2 if first <= last => DomainKind::Slave {
                    first,
                    last,
                    master: (p1 & 0xf) as u8,
                },
                _ => return None,
            };
            *d = Domain {
                kind,
                noise_aware_capable: aware[i],
                noise_unaware_order: (p2 & 0xf) as u8,
                noise_aware_order: aware[i].then_some(((p2 >> 4) & 0xf) as u8),
                force_noise_unaware: aware[i] && (p2 & 0x100) != 0,
            };
        }
        for d in &domains {
            if let DomainKind::Slave { master, .. } = d.kind {
                if !matches!(
                    domains.get(usize::from(master))?.kind,
                    DomainKind::Master { .. }
                ) {
                    return None;
                }
            }
        }
        Some(Self {
            sampling_ms,
            domains,
        })
    }
}
/// Clock-domain class-1 wire geometry in the captured GV100 firmware.
pub const CLK_DOMAIN_SURFACE: u32 = 0x79d30;
pub const CLK_DOMAIN_HEADER_SIZE: usize = 0x70;
pub const CLK_DOMAIN_ENTRY_SIZE: usize = 0x190;
pub const CLK_DOMAIN_CLASS: u8 = 1;
pub const CLK_UNIT: u8 = 0x0d;

/// Optional host-exported auxiliary masks and actual number of VOLT rails.
/// GV100 firmware class-1 constructors do not read entry +0x18; callers may
/// use zero for that unused field without claiming stock-host mask parity.
#[derive(Clone, Copy)]
pub struct ClockDomainWireInputs {
    pub object_aux_masks: [u32; 10],
    /// Number of actually registered VOLT rails (stock uses highest index + 1).
    pub rail_count: u8,
}

/// Writes the firmware-consumed group header. E32 masks are derived from the
/// complete parsed topology. Zero offset is an explicit no-offset policy; it
/// must not replace the independently configured VOLT/CLK_PROG limits.
pub fn write_domain_header(
    table: &ClockTable,
    input: &ClockDomainWireInputs,
    out: &mut [u8; CLK_DOMAIN_HEADER_SIZE],
) -> Option<()> {
    if !(1..=4).contains(&input.rail_count) {
        return None;
    }
    let mut prog = 0u32;
    let mut master = 0u32;
    for (i, d) in table.domains.iter().enumerate() {
        match d.kind {
            DomainKind::Master { .. } => {
                prog |= 1 << i;
                master |= 1 << i;
            }
            DomainKind::Slave { .. } => prog |= 1 << i,
            DomainKind::Fixed { .. } => {}
        }
    }
    for byte in out.iter_mut() {
        *byte = core::hint::black_box(0);
    }
    crate::gpu::pmu_pmgr::write_boardobjgrp_e32_header(out, CLK_DOMAIN_CLASS, 10, 0x3ff);
    out[0x0c..0x10].copy_from_slice(&prog.to_le_bytes());
    out[0x10..0x14].copy_from_slice(&master.to_le_bytes());
    out[0x14..0x16].copy_from_slice(&table.sampling_ms.to_le_bytes());
    out[0x1c] = 0x31; // GV100 PMU class-1 constructor contract.
                      // Stock 580 _nv019963rm initializes override/debug false, monotonicity
                      // and smoothing true, final control flag false.
    out[0x1f] = 1;
    out[0x20] = 1;
    out[0x24] = input.rail_count;
    Some(())
}

/// Serializes a single domain. Callers must also initialize every actual
/// CLK_PROG, VOLT and VFE dependency before issuing refresh; success here
/// is neither a PMU acceptance nor evidence that a curve is safe.
pub fn write_domain_entry(
    table: &ClockTable,
    input: &ClockDomainWireInputs,
    index: usize,
    out: &mut [u8; CLK_DOMAIN_ENTRY_SIZE],
) -> Option<()> {
    if !(1..=4).contains(&input.rail_count) {
        return None;
    }
    let d = *table.domains.get(index)?;
    const DOMAIN: [u32; 10] = [1, 2, 5, 3, 4, 20, 19, 7, 26, 6];
    const API: [u32; 10] = [1, 2, 0x10, 4, 8, 0x100000, 0x80000, 0x40, 0x200000, 0x20];
    for byte in out.iter_mut() {
        *byte = core::hint::black_box(0);
    }
    out[0x02..0x04].copy_from_slice(&(index as u16).to_le_bytes());
    out[0x04..0x08].copy_from_slice(&DOMAIN[index].to_le_bytes());
    out[0x08..0x0c].copy_from_slice(&API[index].to_le_bytes());
    // Stock 580 _nv013024rm maps HAL entry+4 to constructor +0x35;
    // _nv020269rm copies that byte to wire +0x0c. Constructor +0x36
    // is initialized to zero. HAL 3 values are the B3 capability table.
    out[0x0c] = u8::from(d.noise_aware_capable);
    out[0x0d] = 0;
    match d.kind {
        DomainKind::Fixed { freq_mhz } => {
            out[0] = 3;
            out[0x14..0x16].copy_from_slice(&freq_mhz.to_le_bytes());
        }
        DomainKind::Master {
            first,
            last,
            delta_min,
            delta_max,
        } => {
            out[0] = 5;
            out[0x18..0x1c].copy_from_slice(&input.object_aux_masks[index].to_le_bytes());
            out[0x1c] = first;
            out[0x1d] = last;
            out[0x1e] = u8::from(d.force_noise_unaware);
            out[0x28..0x2a].copy_from_slice(&delta_min.to_le_bytes());
            out[0x2a..0x2c].copy_from_slice(&delta_max.to_le_bytes());
            out[0x54] = d.noise_unaware_order;
            out[0x55] = d.noise_aware_order.unwrap_or(0xff);
            let mut slaves = 0u32;
            for (i, other) in table.domains.iter().enumerate() {
                if let DomainKind::Slave { master, .. } = other.kind {
                    if usize::from(master) == index {
                        slaves |= 1 << i;
                    }
                }
            }
            out[0x5c..0x60].copy_from_slice(&slaves.to_le_bytes());
        }
        DomainKind::Slave {
            first,
            last,
            master,
        } => {
            if !matches!(
                table.domains.get(usize::from(master))?.kind,
                DomainKind::Master { .. }
            ) {
                return None;
            }
            out[0] = 6;
            out[0x18..0x1c].copy_from_slice(&input.object_aux_masks[index].to_le_bytes());
            out[0x1c] = first;
            out[0x1d] = last;
            out[0x1e] = u8::from(d.force_noise_unaware);
            out[0x54] = d.noise_unaware_order;
            out[0x55] = d.noise_aware_order.unwrap_or(0xff);
            out[0x59] = master;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use alloc::{vec, vec::Vec};
    fn fixture() -> Vec<u8> {
        let mut r = vec![0u8; 512];
        r[0..6].copy_from_slice(b"\xff\xb8BIT\0");
        r[8..11].copy_from_slice(&[12, 6, 1]);
        r[12..18].copy_from_slice(&[b'C', 2, 12, 0, 32, 0]);
        r[40..44].copy_from_slice(&64u32.to_le_bytes());
        r[64..71].copy_from_slice(&[0x10, 7, 9, 10, 3, 0xe8, 3]);
        let entries = [
            (1, 0x0404, 0, 0x11),
            (2, 0x0808, 0, 0x22),
            (1, 0x0303, 0, 0x33),
            (2, 0x0909, 0, 0x44),
            (2, 0x0705, 7, 0x55),
            (2, 0x0a0a, 0, 0x66),
            (0, 0xffff, 540, 0xff),
            (1, 0x0200, 0, 0x77),
            (0, 0xffff, 3, 0xff),
            (0, 0xffff, 0, 0xff),
        ];
        for (i, (f, p0, p1, p2)) in entries.into_iter().enumerate() {
            let e = 71 + 9 * i;
            r[e] = f;
            r[e + 1..e + 3].copy_from_slice(&(p0 as u16).to_le_bytes());
            r[e + 3..e + 7].copy_from_slice(&(p1 as u32).to_le_bytes());
            r[e + 7..e + 9].copy_from_slice(&(p2 as u16).to_le_bytes());
        }
        r
    }
    #[test]
    fn b3_clock_table_and_topology() {
        let r = fixture();
        let t = ClockTable::parse(&r, 0, 512, 0).unwrap();
        assert_eq!(t.sampling_ms, 1000);
        assert_eq!(
            t.domains[0].kind,
            DomainKind::Master {
                first: 4,
                last: 4,
                delta_min: 0,
                delta_max: 0
            }
        );
        assert_eq!(
            t.domains[4].kind,
            DomainKind::Slave {
                first: 5,
                last: 7,
                master: 7
            }
        );
        assert_eq!(t.domains[6].kind, DomainKind::Fixed { freq_mhz: 540 });
        assert_eq!(t.domains[8].kind, DomainKind::Fixed { freq_mhz: 3 });
        assert_eq!(t.domains[0].noise_aware_order, Some(1));
        assert_eq!(t.domains[4].noise_aware_order, None);
    }
    #[test]
    fn rejects_truncation_wrong_hal_and_broken_master() {
        let r = fixture();
        for n in 0..161 {
            assert!(
                ClockTable::parse(&r[..n], 0, 512, 0).is_none(),
                "truncation {n}"
            );
        }
        let mut b = fixture();
        b[68] = 2;
        assert!(ClockTable::parse(&b, 0, 512, 0).is_none());
        let mut b = fixture();
        b[71 + 4 * 9 + 3] = 6;
        assert!(ClockTable::parse(&b, 0, 512, 0).is_none());
    }
    #[test]
    fn remaps_extended_table_pointer() {
        let mut r = fixture();
        r.copy_within(64..161, 264);
        r[40..44].copy_from_slice(&64u32.to_le_bytes());
        assert_eq!(ClockTable::parse(&r, 0, 32, 200).unwrap().sampling_ms, 1000);
    }
    #[test]
    fn firmware_domain_layout_preserves_topology_and_limits() {
        let t = ClockTable::parse(&fixture(), 0, 512, 0).unwrap();
        let mut inp = ClockDomainWireInputs {
            object_aux_masks: [0; 10],
            rail_count: 1,
        };
        inp.object_aux_masks[0] = 0x1234;
        let mut h = [0u8; CLK_DOMAIN_HEADER_SIZE];
        write_domain_header(&t, &inp, &mut h).unwrap();
        assert_eq!(&h[..4], &[1, 32, 1, 0]);
        assert_eq!(u32::from_le_bytes(h[8..12].try_into().unwrap()), 0x3ff);
        assert_eq!(u32::from_le_bytes(h[12..16].try_into().unwrap()), 0xbf);
        assert_eq!(u32::from_le_bytes(h[16..20].try_into().unwrap()), 0x85);
        assert_eq!(h[0x1c], 0x31);
        assert_eq!(h[0x1f..0x21], [1, 1]);
        assert_eq!(h[0x24], 1);
        let mut e = [0u8; CLK_DOMAIN_ENTRY_SIZE];
        write_domain_entry(&t, &inp, 0, &mut e).unwrap();
        assert_eq!(e[0], 5);
        assert_eq!(e[0x0c], 1);
        assert_eq!(e[0x0d], 0);
        assert_eq!(
            u32::from_le_bytes(e[0x18..0x1c].try_into().unwrap()),
            0x1234
        );
        assert_eq!(e[0x1c..0x1e], [4, 4]);
        assert_eq!(u32::from_le_bytes(e[0x5c..0x60].try_into().unwrap()), 0x2a);
        assert_eq!(e[0x20..0x28], [0; 8]);
        assert_eq!(e[0x2c..0x54], [0; 40]);
        write_domain_entry(&t, &inp, 4, &mut e).unwrap();
        assert_eq!(e[0], 6);
        assert_eq!(e[0x59], 7);
        assert_eq!(e[0x55], 0xff);
        write_domain_entry(&t, &inp, 6, &mut e).unwrap();
        assert_eq!(e[0], 3);
        assert_eq!(u16::from_le_bytes(e[0x14..0x16].try_into().unwrap()), 540);
        inp.rail_count = 0;
        assert!(write_domain_header(&t, &inp, &mut h).is_none());
        assert!(write_domain_entry(&t, &inp, 0, &mut e).is_none());
    }
    #[test]
    fn b3_hal3_capabilities_are_in_firmware_offsets() {
        let t = ClockTable::parse(&fixture(), 0, 512, 0).unwrap();
        let input = ClockDomainWireInputs {
            object_aux_masks: [0; 10],
            rail_count: 1,
        };
        let expected = [1, 1, 0, 1, 0, 1, 0, 0, 0, 1];
        for (i, &noise) in expected.iter().enumerate() {
            let mut out = [0u8; CLK_DOMAIN_ENTRY_SIZE];
            write_domain_entry(&t, &input, i, &mut out).unwrap();
            assert_eq!(out[0x0c], noise, "domain {i}");
            assert_eq!(out[0x0d], 0, "domain {i}");
        }
    }
}
