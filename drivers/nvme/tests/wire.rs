use aluminos_nvme::{wire::*, Error};
#[test]
fn capabilities_keep_full_queue_range_and_bound_mmio() {
    let c = Capabilities::parse((1 << 37) | 0xffff | (3 << 32) | (2 << 24)).unwrap();
    assert_eq!(c.queue_entries, 65536); assert_eq!(c.doorbell_stride, 32);
    assert_eq!(c.ready_timeout_ns, 1_500_000_000);
    assert_eq!(c.doorbell(1, true, 0x1064), Ok(0x1060));
    assert_eq!(c.doorbell(1, true, 0x1063), Err(Error::Bounds));
    for cap in [0, 1 << 37, (1 << 37) | 7 | (1 << 48)] {
        assert_eq!(Capabilities::parse(cap), Err(Error::Unsupported));
    }
}
#[test]
fn read_write_encoding_is_little_endian_and_zero_based() {
    let mut command = Command::read_write(true, 0xabcd, 7, 0x1122334455667788, 65536).unwrap();
    command.set_prps(0x123456789000, 0x12345678a000);
    let bytes = command.bytes();
    assert_eq!(&bytes[..8], &[1,0,0xcd,0xab,7,0,0,0]);
    assert_eq!(&bytes[24..32], &0x123456789000u64.to_le_bytes());
    assert_eq!(&bytes[40..48], &0x1122334455667788u64.to_le_bytes());
    assert_eq!(&bytes[48..52], &[255,255,0,0]);
    for (ns,lba,count) in [(0,0,1),(u32::MAX,0,1),(1,0,0),(1,0,65537),(1,u64::MAX,2)] {
        assert_eq!(Command::read_write(false,0,ns,lba,count), Err(Error::Bounds));
    }
    assert!(Command::read_write(false,0,1,u64::MAX,1).is_ok());
}
#[test]
fn completion_preserves_status_and_phase_independently() {
    let mut bytes = [0;16]; bytes[..4].copy_from_slice(&42u32.to_le_bytes());
    bytes[8..14].copy_from_slice(&[5,0,3,0,0x34,0x12]);
    for status in [0u16, 2, 0x102, 0x8002, 0xfffe] {
        for phase in [0,1] {
            bytes[14..].copy_from_slice(&(status|phase).to_le_bytes());
            let c=Completion::parse(bytes);
            assert_eq!((c.result,c.sq_head,c.sq_id,c.cid),(42,5,3,0x1234));
            assert_eq!(c.phase,phase!=0); assert_eq!(c.status,status>>1);
        }
    }
}
#[test]
fn prps_cover_exact_boundary_and_reject_overflow_or_third_page() {
    for offset in (0..4096u64).step_by(4) {
        let address=0x10000+offset; let remaining=4096-offset as usize;
        assert_eq!(direct_prps(address,remaining),Ok((address,0)));
        assert_eq!(direct_prps(address,remaining+1),Ok((address,0x11000)));
        assert_eq!(direct_prps(address,remaining+4096),Ok((address,0x11000)));
        assert_eq!(direct_prps(address,remaining+4097),Err(Error::Bounds));
    }
    for (address,bytes) in [(0,1),(0x1001,4),(0x1000,0),(u64::MAX-3,8)] {
        assert_eq!(direct_prps(address,bytes),Err(Error::Bounds));
    }
}
