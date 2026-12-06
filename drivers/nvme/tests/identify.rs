use aluminos_nvme::{identify::*, Error};
fn controller() -> [u8;4096] {
    let mut b=[0;4096];b[512]=0x66;b[513]=0x44;b[516..520].copy_from_slice(&8u32.to_le_bytes());b
}
fn namespace(shift:u8) -> [u8;4096] {
    let mut b=[0;4096];b[..8].copy_from_slice(&1024u64.to_le_bytes());b[8..16].copy_from_slice(&1024u64.to_le_bytes());b[130]=shift;b
}
#[test]
fn controller_limits_and_entry_sizes_must_match_our_wire_contract() {
    let mut b=controller();assert_eq!(ControllerInfo::parse(&b).unwrap().max_transfer_bytes,None);
    b[77]=7;b[525]=1;let info=ControllerInfo::parse(&b).unwrap();
    assert_eq!(info.max_transfer_bytes,Some(512*1024));assert!(info.volatile_write_cache);
    for mdts in 52..=255 { b[77]=mdts;assert_eq!(ControllerInfo::parse(&b),Err(Error::Unsupported)); }
    for (offset,value) in [(512,0x55),(512,0x77),(512,0x56),(513,0x33),(513,0x55)] {
        b=controller();b[offset]=value;assert!(ControllerInfo::parse(&b).is_err());
    }
    b=controller();b[516]=0;assert!(ControllerInfo::parse(&b).is_err());
}
#[test]
fn namespace_formats_keep_physical_blocks_distinct_from_512_byte_sectors() {
    for shift in [9,12] {
        let mut b=namespace(shift);b[99]=1;let n=Namespace::parse(7,&b).unwrap();let factor=1u32<<(shift-9);
        assert_eq!((n.id(),n.blocks(),n.sectors(),n.block_bytes(),n.read_only()),(7,1024,1024*u64::from(factor),1<<shift,true));
        assert_eq!(n.range(u64::from(factor)*1023,factor,8192).unwrap(),Range{lba:1023,blocks:1,bytes:1<<shift});
        for (start,count,max) in [(0,0,8192),(n.sectors(),factor,8192),(u64::MAX,factor,8192),(0,factor,511)] {
            assert_eq!(n.range(start,count,max),Err(Error::Bounds));
        }
        if shift==12 {for start in 1..8 { assert_eq!(n.range(start,8,4096),Err(Error::Bounds)); }
            for count in 1..8 {assert_eq!(n.range(0,count,4096),Err(Error::Bounds));}}
    }
}
#[test]
fn format_selection_metadata_and_capacity_fail_closed() {
    for mutation in 0..9 {
        let mut b=namespace(9);
        match mutation {0=>b[25]=16,1=>b[26]=1,2=>b[26]=16,3=>b[29]=1,4=>b[128]=8,5=>b[130]=8,
            6=>b[..8].fill(0),7=>b[8..16].copy_from_slice(&2048u64.to_le_bytes()),_=>b[16..24].copy_from_slice(&2048u64.to_le_bytes())}
        assert!(Namespace::parse(1,&b).is_err(),"mutation {mutation}");
    }
    let mut b=namespace(12);b[..8].copy_from_slice(&u64::MAX.to_le_bytes());assert!(Namespace::parse(1,&b).is_err());
    b=namespace(9);b[25]=1;b[26]=1;b[134]=12;assert_eq!(Namespace::parse(1,&b).unwrap().block_bytes(),4096);
}
#[test]
fn active_namespace_pages_reject_aliases_gaps_after_terminator_and_backward_cursor() {
    let mut b=[0;4096];b[..4].copy_from_slice(&7u32.to_le_bytes());b[4..8].copy_from_slice(&42u32.to_le_bytes());
    let page=ActiveNamespaces::parse(3,&b).unwrap();assert_eq!(page.ids(),&[7,42]);assert_eq!(page.next_after(),None);
    assert!(ActiveNamespaces::parse(7,&b).is_err());
    for id in [0,7,u32::MAX] {b[..4].copy_from_slice(&id.to_le_bytes());b[4..8].copy_from_slice(&7u32.to_le_bytes());assert!(ActiveNamespaces::parse(0,&b).is_err());}
    for (i,chunk) in b.chunks_exact_mut(4).enumerate(){chunk.copy_from_slice(&(i as u32+1).to_le_bytes());}
    let page=ActiveNamespaces::parse(0,&b).unwrap();assert_eq!(page.ids().len(),1024);assert_eq!(page.next_after(),Some(1024));
    assert!(ActiveNamespaces::parse(1024,&b).is_err());assert!(ActiveNamespaces::parse(1024,&[0;4096]).unwrap().ids().is_empty());
}
#[test]
fn truncated_identify_data_never_reaches_field_accesses() {
    let b=namespace(9);
    for len in 0..4096 {assert!(ControllerInfo::parse(&b[..len]).is_err());assert!(Namespace::parse(1,&b[..len]).is_err());assert!(ActiveNamespaces::parse(0,&b[..len]).is_err());}
    assert!(Namespace::parse(0,&b).is_err());assert!(Namespace::parse(u32::MAX,&b).is_err());
}

#[test]
fn apst_table_builds_staged_non_operational_transitions_within_latency_budget() {
    let mut b = controller();
    b[263] = 4; // NPSS = 4 => 5 power states (PS0..PS4)
    b[265] = 1; // APSTA bit 0 = APST supported
    let set_ps = |buf: &mut [u8], ps: usize, mp: u16, flags: u8, enlat: u32, exlat: u32| {
        let off = 2048 + ps * 32;
        buf[off..off + 2].copy_from_slice(&mp.to_le_bytes());
        buf[off + 3] = flags;
        buf[off + 4..off + 8].copy_from_slice(&enlat.to_le_bytes());
        buf[off + 8..off + 12].copy_from_slice(&exlat.to_le_bytes());
    };
    set_ps(&mut b, 0, 350, 0x00, 0, 0);          // PS0: 3.50 W op
    set_ps(&mut b, 1, 240, 0x00, 0, 0);          // PS1: 2.40 W op
    set_ps(&mut b, 2, 190, 0x00, 0, 0);          // PS2: 1.90 W op
    set_ps(&mut b, 3, 250, 0x03, 1500, 2500);    // PS3: 25 mW non-op (MPS=1, NOPS=1), 4 ms total
    set_ps(&mut b, 4, 30, 0x03, 4000, 10000);    // PS4: 3 mW non-op (MPS=1, NOPS=1), 14 ms total

    let info = ControllerInfo::parse(&b).unwrap();
    assert!(info.apst_supported);
    assert_eq!(info.power_state_count, 5);
    assert_eq!(info.power_states[0].max_power_tenth_mw, 35_000);
    assert_eq!(info.power_states[3].max_power_tenth_mw, 250);
    assert!(info.power_states[3].non_operational);
    assert_eq!(info.power_states[4].max_power_tenth_mw, 30);

    let (table, deepest) = info.build_apst_table(DEFAULT_APST_MAX_LATENCY_US).unwrap();
    assert_eq!(deepest, 4);
    let entry = |ps: usize| u64::from_le_bytes(table[ps * 8..ps * 8 + 8].try_into().unwrap());
    // PS0..PS2 transition to PS3 after 250 ms (deep-sleep floor for 4 ms lat);
    // PS3 transitions to PS4 after 350 ms (25 * 14 ms).
    for ps in 0..=2 {
        assert_eq!((entry(ps) >> 3) & 0x1f, 3);
        assert_eq!((entry(ps) >> 8) & 0xff_ffff, 250);
    }
    assert_eq!((entry(3) >> 3) & 0x1f, 4);
    assert_eq!((entry(3) >> 8) & 0xff_ffff, 350);
    assert_eq!(entry(4), 0);

    // Tight 5 ms budget allows PS3 (4 ms) but excludes PS4 (14 ms).
    let (tight, tight_deepest) = info.build_apst_table(5_000).unwrap();
    assert_eq!(tight_deepest, 3);
    assert_eq!((u64::from_le_bytes(tight[24..32].try_into().unwrap()) >> 3) & 0x1f, 0);

    // Unsupported APSTA disables APST cleanly.
    b[265] = 0;
    assert_eq!(ControllerInfo::parse(&b).unwrap().build_apst_table(DEFAULT_APST_MAX_LATENCY_US), None);
}
