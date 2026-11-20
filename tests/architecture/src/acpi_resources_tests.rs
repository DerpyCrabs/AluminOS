#[path = "../../../kernel/src/acpi_resources.rs"]
mod resources;
use resources::{fixed_resources, Space};
fn table() -> [u8; 276] {
    let mut b = [0; 276]; b[..4].copy_from_slice(b"FACP");
    b[4..8].copy_from_slice(&276u32.to_le_bytes()); b[8] = 6; b
}
fn checksum(b: &mut [u8]) { b[9] = 0; b[9] = 0u8.wrapping_sub(b.iter().fold(0u8, |a,b| a.wrapping_add(*b))); }
#[test]
fn fixed_resources_prefer_extended_and_retain_smi_width() {
    let mut b = table();
    b[48..52].copy_from_slice(&0xb2u32.to_le_bytes());
    b[56..60].copy_from_slice(&0x600u32.to_le_bytes()); b[88] = 4;
    b[148] = 1; b[149] = 32; b[152..160].copy_from_slice(&0x700u64.to_le_bytes());
    checksum(&mut b);
    let r = fixed_resources(&b).unwrap(); let r: Vec<_> = r.iter().flatten().collect();
    assert_eq!(r.len(),2); assert_eq!((r[0].start,r[0].bytes,r[0].space),(0xb2,1,Space::Port));
    assert_eq!((r[1].start,r[1].bytes),(0x700,4));
    b[152..160].fill(0); checksum(&mut b);
    assert_eq!(fixed_resources(&b).unwrap()[1].unwrap().start,0x600);
}
#[test]
fn reduced_hardware_and_invalid_spans_are_not_resource_grants() {
    let mut b = table(); b[112..116].copy_from_slice(&(1u32<<20).to_le_bytes()); checksum(&mut b);
    assert!(fixed_resources(&b).unwrap().iter().all(Option::is_none));
    b[112..116].fill(0); b[56..60].copy_from_slice(&0xffffu32.to_le_bytes()); b[88]=4; checksum(&mut b);
    assert!(fixed_resources(&b).is_err());
    b[56..60].fill(0); b[148]=0; b[149]=32; b[150]=1; b[152..160].copy_from_slice(&0x1234000u64.to_le_bytes()); checksum(&mut b);
    assert!(fixed_resources(&b).is_err());
    b[150]=0; checksum(&mut b);
    assert_eq!(fixed_resources(&b).unwrap()[0].unwrap().space,Space::Memory);
}

#[test]
fn physical_fadt_gpe_blocks_use_byte_lengths() {
    let resources = fixed_resources(include_bytes!("../fixtures/mind-fadt.bin")).unwrap();
    for (start, bytes) in [(0x1860, 32), (0x1810, 24)] {
        assert!(resources.iter().flatten().any(|r| r.start == start && r.bytes == bytes && r.space == Space::Port));
    }
}
