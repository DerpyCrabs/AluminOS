#[path = "../../../kernel/src/intel/intel_guc_transport.rs"]
mod ct;
use ct::*;
#[path = "../../../kernel/src/intel/intel_gpu.rs"]
mod gpu;
use crate::q35_dma as q35;
use crate::intel_guc_firmware;
use intel_guc_firmware as firmware;
use crate::intel_guc_upload as upload;
use upload as intel_guc_upload;
#[path = "../../../kernel/src/intel/intel_gt.rs"]
mod gt;
#[path = "../../../kernel/src/intel/intel_ggtt.rs"]
mod ggtt;

#[test]
fn ggtt_readback_waits_for_exact_value_without_rewriting() {
    let mut values=[0,0,0x1234].into_iter();let mut clock=0;
    assert_eq!(ggtt::await_readback(0x1234,||Ok::<_,()>(values.next().unwrap()),||{clock+=1;clock}),Ok(2));
    let mut reads=0;
    assert_eq!(ggtt::await_readback(1,||{reads+=1;Ok::<_,()>(0)},||0),
        Err(ggtt::ReadbackError::Timeout{observed:0}));
    assert_eq!(reads,4097);
    let mut clock=0;
    assert_eq!(ggtt::await_readback(1,||Ok::<_,()>(0),||{clock+=1_000_000;clock}),
        Err(ggtt::ReadbackError::Timeout{observed:0}));
    let mut times=[5,4].into_iter();
    assert_eq!(ggtt::await_readback(1,||Ok::<_,()>(0),||times.next().unwrap()),Err(ggtt::ReadbackError::Clock));
    assert_eq!(ggtt::await_readback(1,||Err(7),||0),Err(ggtt::ReadbackError::Io(7)));
}
#[path = "../../../kernel/src/intel/intel_guc_boot.rs"]
mod boot;
#[test]
fn rcs_ads_admission_preserves_private_storage_and_disables_automatic_reset(){
    let mut ads=vec![0;boot::ads_bytes(4096).unwrap()];
    boot::initialize_ads(&mut ads,boot::ADS_BASE,4096,32).unwrap();
    boot::admit_rcs(&mut ads,boot::ADS_BASE,4096,boot::GOLDEN_RCS).unwrap();
    let word=|at|u32::from_le_bytes(ads[at..at+4].try_into().unwrap());
    assert_eq!(word(4116),0x07200000);assert_eq!(word(4180),52864);
    assert_eq!(word(boot::SYSTEM_INFO+512),1);assert_eq!(ads[boot::SYSTEM_INFO],0);
    assert!(ads[boot::SYSTEM_INFO+1..boot::SYSTEM_INFO+512].iter().all(|&v|v==32));
    assert_eq!(word(boot::POLICIES+76),1);
    assert!(ads[boot::PRIVATE..].iter().all(|&v|v==0));
    for golden in [0,1,boot::ADS_BASE,boot::LOG_BASE,(1<<32)-4096]{
        let old=ads.clone();assert!(boot::admit_rcs(&mut ads,boot::ADS_BASE,4096,golden).is_err());
        assert_eq!(ads,old);
    }
}
#[test]
fn media_ads_admits_only_vcs0_with_its_own_context_size() {
    let mut ads = vec![0; boot::ads_bytes(4096).unwrap()];
    boot::initialize_ads(&mut ads, 0xa000000, 4096, 32).unwrap();
    boot::admit_vcs0(&mut ads, 0xa000000, 4096, 0xd000000, 0xe010000).unwrap();
    let word = |at| u32::from_le_bytes(ads[at..at+4].try_into().unwrap());
    for class in 0..16 {
        assert_eq!(word(boot::SYSTEM_INFO+512+4*class), u32::from(class == 1));
    }
    assert_eq!(ads[boot::SYSTEM_INFO+32], 0);
    assert_eq!(word(4120), 0xe010000);
    assert_eq!(word(4184), 3712);
}

#[test]
fn vcs_batches_use_ppgtt_fetch_and_global_post_sync() {
    let words = lrc::vcs_batch_commands(0x1234567800, 0xe040000, 7).unwrap();
    assert_eq!(words, [0x04000001, 0x18800101, 0x34567800, 0x12,
        0x13000002, 0, 0, 0, 0x13004002, 0xe040004, 0, 7,
        0x01000000, 0x04000001, 0x02800000, 0]);
    assert!(lrc::vcs_batch_commands(0x100003, 0xe040000, 7).is_err());
    assert!(lrc::vcs_batch_commands(0x100000, 1 << 32, 7).is_err());
}

#[test]
fn vcs0_restore_uses_video_registers_and_its_own_ring() {
    let mut image = vec![0xff; lrc::VCS_BYTES];
    let descriptor = lrc::initialize_vcs0(&mut image, 0xe020000, 0xe030000, 0x126000).unwrap();
    let word = |i:usize| u32::from_le_bytes(image[4096+i*4..4100+i*4].try_into().unwrap());
    assert_eq!(word(2), 0x1c0244);
    assert_eq!(word(9), 0xe030000);
    assert_eq!(word(0x33), 0x126000);
    assert_eq!(word(0x34), (0x0a<<23)|1);
    assert_eq!(lrc::vcs_registration(1, descriptor).unwrap(),
               [1,1,1,1,0,0,0,0,0,0xe02011d,0]);
}

#[test]
fn rcs_registration_has_single_engine_no_multi_lrc_queue(){
    assert_eq!(lrc::registration(1,0x0700011d),Ok([1,1,0,1,0,0,0,0,0,0x0700011d,0]));
    assert_eq!(lrc::registration(1,0x07000119),Ok([1,1,0,1,0,0,0,0,0,0x07000119,0]));
    for (id,addr) in [(65535,0x0700011d),(u32::MAX,0x0700011d),(1,0x11d),(1,0x07000118),(1,0x0700011f)]{
        assert!(lrc::registration(id,addr).is_err());
    }
}
#[path = "../../../kernel/src/intel/intel_guc_mmio.rs"]
mod mmio;
#[path = "../../../kernel/src/intel/intel_hwconfig.rs"]
mod hwconfig;
use hwconfig as intel_hwconfig;
#[path = "../../../kernel/src/intel/intel_topology.rs"]
mod topology;
#[path = "../../../kernel/src/intel/intel_ppgtt.rs"]
mod ppgtt;
#[path = "../../../kernel/src/intel/intel_lrc.rs"]
mod lrc;
#[test]
fn intel_lrc_restores_rcs_ring_and_full_pml4_address(){
    let mut image=vec![0xaa;lrc::BYTES];
    let descriptor=lrc::initialize(&mut image,lrc::GGTT,lrc::RING_GGTT,lrc::RING_BYTES,0x1234567000,12,74).unwrap();
    assert_eq!(descriptor,0x0700011d);
    let word=|at:usize|u32::from_le_bytes(image[4096+at*4..4100+at*4].try_into().unwrap());
    assert_eq!((word(3),word(5),word(7),word(9),word(11)),(0x90009,0,0,0x07100000,1));
    assert_eq!((word(0x31),word(0x33)),(0x12,0x34567000));
    assert_eq!(word(0x71),1<<24);
    assert!(image[..4096].iter().all(|&b|b==0));assert!(image[8192..lrc::HARDWARE_BYTES].iter().all(|&b|b==0));
    // Independently decode the four LRI groups, preserving exact ABI offsets.
    for (at,regs,posted) in [(1,&[0x2244,0x2034,0x2030,0x2038,0x203c,0x2168,0x2140,0x2110,0x21c0,0x21c4,0x21c8,0x2180,0x22b4,0x2120,0x2124][..],true),
        (0x21,&[0x23a8,0x228c,0x2288,0x2284,0x2280,0x227c,0x2278,0x2274,0x2270],true),
        (0x36,&[0x25a8,0x25ac],true),(0x41,&[0x20c8],false)]{
        let instruction=word(at);assert_eq!(instruction>>23,0x22);
        assert_eq!(((instruction&255)+1)/2,regs.len() as u32);
        assert_ne!(instruction&(1<<19),0);assert_eq!(instruction&(1<<12)!=0,posted);
        for (i,&reg) in regs.iter().enumerate(){assert_eq!(word(at+1+2*i),reg);}
    }
    assert_eq!(word(0x44),0x05000001);
}
#[test]
fn intel_rcs_restore_batches_use_owned_state_and_bounded_extents(){
    let mut image=vec![0xaa;lrc::BYTES];
    lrc::initialize(&mut image,lrc::GGTT,lrc::RING_GGTT,4096,0x1234000,12,74).unwrap();
    let word=|byte:usize|u32::from_le_bytes(image[byte..byte+4].try_into().unwrap());
    assert_eq!(word(4096+0x13*4),0x0700f005);
    assert_eq!(word(4096+0x15*4),0x0700e002);
    assert_eq!(word(4096+0x17*4),0x340);
    let w=|at:usize|word(lrc::INDIRECT+at*4);
    for (at,source) in [(0,0x0700108c),(10,0x0700131c),(17,0x07001214)]{
        assert_eq!(w(at),0x14c80002);assert_eq!(w(at+1),0x600);
        assert_eq!(w(at+2),source);assert_eq!(w(at+3),0);
    }
    for (at,dest) in [(4,0x3a8),(7,0x3a8),(14,0x84)]{
        assert_eq!((w(at),w(at+1),w(at+2)),(0x150c0001,0x600,dest));
    }
    assert_eq!((w(21),w(22),w(23)),(0x11020001,0x4208,1));
    assert_eq!((w(24),w(25),w(26),w(27),w(28)),(0x0e01c003,0,0x4208,0,0));
    assert!(image[lrc::INDIRECT+29*4..lrc::INDIRECT+2048].iter().all(|&b|b==0));
    let pc = |at: usize| word(lrc::PER_CONTEXT + at * 4);
    assert_eq!([pc(0), pc(1), pc(2), pc(3), pc(4), pc(5), pc(6), pc(7), pc(8), pc(9), pc(10), pc(11), pc(12), pc(13)],
        [0, 0x1100_0009, 0x209c, 0x1000_0000, 0x6208, 0x0020_0020, 0x7004, 0x0800_0800, 0x7044, 0x0020_0020, 0x7304, 0x2000_2000, 0, 0x0500_0000]);
    assert!(image[lrc::PER_CONTEXT+14*4..].iter().all(|&b|b==0));
    let helper=lrc::INDIRECT+2048;
    assert_eq!(word(helper+4),0x0700eff8);assert_eq!(word(helper+7*4),0x0700eff8);
    assert_eq!(word(helper+4*4),0x05008000);assert_eq!(word(helper+5*4),0x00800000);
    assert_eq!(word(helper+10*4),0x05000000);
    assert!(image[lrc::PER_CONTEXT-8..lrc::PER_CONTEXT].iter().all(|&b|b==0));
}
#[test]
fn intel_lrc_rejects_invalid_inputs_before_changing_backing(){
    for (context,ring,bytes,pml4,arch,release) in [
        (lrc::GGTT,lrc::RING_GGTT,4096,4097,12,74),(lrc::GGTT,lrc::GGTT,4096,4096,12,74),
        (lrc::GGTT,lrc::RING_GGTT,0,4096,12,74),(lrc::GGTT,lrc::RING_GGTT,4096,1<<40,12,74),
        (1<<32,lrc::RING_GGTT,4096,4096,12,74),(lrc::GGTT,lrc::RING_GGTT,4096,4096,20,74),
        (lrc::GGTT,lrc::RING_GGTT,4096,4096,12,70)]{
        let mut image=vec![0xaa;lrc::BYTES];
        assert!(lrc::initialize(&mut image,context,ring,bytes,pml4,arch,release).is_err());
        assert!(image.iter().all(|&b|b==0xaa));
    }
}
#[test]
fn lrc_client_state_reset_and_ring_transfer() {
    let mut full = vec![0u8; lrc::BYTES];
    lrc::initialize(&mut full, lrc::GGTT, lrc::RING_GGTT, lrc::RING_BYTES, 0x1234_5000, 12, 74).unwrap();
    let mut fresh = vec![0x55u8; lrc::CLIENT_STATE_BYTES];
    lrc::reset_client_state(&mut fresh, lrc::GGTT, lrc::RING_GGTT, lrc::RING_BYTES, 0x1234_5000, 0x18a0_04a0, 0x4a0).unwrap();
    let w = |buf: &[u8], dword: usize| u32::from_le_bytes(buf[dword * 4..(dword + 1) * 4].try_into().unwrap());
    assert_eq!(w(&fresh, 3), 0x0009_0009);
    assert_eq!(w(&fresh, 5), 0x18a0_04a0);
    assert_eq!(w(&fresh, 7), 0x4a0);
    assert_eq!(w(&fresh, 9), lrc::RING_GGTT as u32);
    assert_eq!(w(&fresh, 11), 1);
    assert_eq!(&fresh[4096..], &vec![0u8; lrc::CLIENT_STATE_BYTES - 4096][..]);
    let mut incoming = fresh.clone();
    incoming[3 * 4..4 * 4].copy_from_slice(&0xffff_0008u32.to_le_bytes());
    incoming[4096..4100].copy_from_slice(&0xdead_beefu32.to_le_bytes());
    let mut outgoing = vec![0u8; lrc::CLIENT_STATE_BYTES];
    outgoing[5 * 4..6 * 4].copy_from_slice(&0xef60_0a40u32.to_le_bytes());
    outgoing[7 * 4..8 * 4].copy_from_slice(&0xa40u32.to_le_bytes());
    outgoing[9 * 4..10 * 4].copy_from_slice(&(lrc::RING_GGTT as u32).to_le_bytes());
    outgoing[11 * 4..12 * 4].copy_from_slice(&1u32.to_le_bytes());
    lrc::transfer_ring_state(&mut incoming, &outgoing).unwrap();
    assert_eq!(w(&incoming, 3), 0xffff_0008);
    assert_eq!(w(&incoming, 5), 0xef60_0a40);
    assert_eq!(w(&incoming, 7), 0xa40);
    assert_eq!(w(&incoming, 1024), 0xdead_beef);
}
fn walk_ppgtt(arena:&[u8],dma:u64,gpu:u64)->Option<u64>{
    let read=|index:usize|u64::from_le_bytes(arena[index*8..index*8+8].try_into().unwrap());
    let mut table=0;
    for shift in [39,30,21]{
        let entry=read(table*512+((gpu>>shift)&511) as usize);
        if entry&1==0{return None;}
        assert_eq!(entry&4095,3);table=((entry&!4095)-dma) as usize/4096;
    }
    let leaf=read(table*512+((gpu>>12)&511) as usize);
    if leaf&1==0{None}else{Some(leaf)}
}
#[test]
fn ppgtt_walks_all_levels_and_preserves_permissions_cache_and_holes(){
    let addresses=[0,0x1ff000,0x200000,0x3ffff000,0x40000000,0x7ffffff000,0x8000000000,(1<<48)-4096];
    let maps:Vec<_>=addresses.iter().enumerate().map(|(i,&gpu)|ppgtt::Mapping{
        gpu,dma:0x200000+i as u64*4096,bytes:4096,writable:i%2==0,pat:(i%5) as u8}).collect();
    let mut arena=vec![0xaa;32*4096];let used=ppgtt::build(&mut arena,0x100000,&maps).unwrap();
    assert!(used>4 && used<32);
    let bits=[0,8,16,24,128];
    for (i,m) in maps.iter().enumerate(){
        assert_eq!(walk_ppgtt(&arena,0x100000,m.gpu),Some(m.dma|bits[i%5]|1|if m.writable{2}else{0}));
    }
    assert_eq!(walk_ppgtt(&arena,0x100000,4096),None);
    assert!(arena[used*4096..].iter().all(|&byte|byte==0));
}
#[test]
fn ppgtt_rejects_aliasing_tables_duplicate_va_and_invalid_extents(){
    let m=ppgtt::Mapping{gpu:0x100000,dma:0x200000,bytes:4096,writable:true,pat:3};
    for bad in [ppgtt::Mapping{gpu:1,..m},ppgtt::Mapping{gpu:1<<48,..m},ppgtt::Mapping{dma:1<<40,..m},
        ppgtt::Mapping{bytes:0,..m},ppgtt::Mapping{bytes:u64::MAX,..m},ppgtt::Mapping{pat:5,..m},
        ppgtt::Mapping{dma:0x100000,..m}]{
        let mut arena=vec![0xaa;4*4096];assert!(ppgtt::build(&mut arena,0x100000,&[bad]).is_err());
        assert!(arena.iter().all(|&byte|byte==0xaa));
    }
    let mut arena=vec![0;4*4096];
    assert_eq!(ppgtt::build(&mut arena,0x100000,&[m,m]),Err(ppgtt::Error::Overlap));
    assert_eq!(ppgtt::build(&mut arena[..3*4096],0x100000,&[m]),Err(ppgtt::Error::Capacity));
    assert_eq!(ppgtt::build(&mut arena,0x100000,&[m]),Ok(4));
}
#[test]
fn ppgtt_maps_contiguous_payload_across_leaf_table_boundary(){
    let map=ppgtt::Mapping{gpu:0x1ff000,dma:(1<<40)-12288,bytes:12288,writable:true,pat:4};
    let mut arena=vec![0;5*4096];
    assert_eq!(ppgtt::build(&mut arena,0x100000,&[map]),Ok(5));
    for offset in [0,4096,8192]{
        assert_eq!(walk_ppgtt(&arena,0x100000,map.gpu+offset),Some((map.dma+offset)|0x83));
    }
    assert_eq!(walk_ppgtt(&arena,0x100000,map.gpu+12288),None);
    let overflow=ppgtt::Mapping{bytes:16384,..map};
    assert_eq!(ppgtt::build(&mut arena,0x100000,&[overflow]),Err(ppgtt::Error::Address));
}

#[test]
fn ppgtt_zero_reservation_overlays_owned_pages_and_restores_after_unbind(){
    let zero=ppgtt::ZeroRange{gpu:0x1fe000,bytes:5*4096,page_dma:0x800000};
    let mapping=ppgtt::Mapping{gpu:0x1ff000,dma:0x900000,bytes:8192,writable:true,pat:3};
    let mut arena=vec![0xaa;8*4096];
    assert_eq!(ppgtt::build_with_zero(&mut arena,0x100000,&[mapping],Some(zero)),Ok(5));
    for offset in (0..zero.bytes).step_by(4096){
        let gpu=zero.gpu+offset;
        let expected=if (mapping.gpu..mapping.gpu+mapping.bytes).contains(&gpu){
            mapping.dma+gpu-mapping.gpu|0x1b
        }else{zero.page_dma|0x19};
        assert_eq!(walk_ppgtt(&arena,0x100000,gpu),Some(expected));
    }
    assert_eq!(walk_ppgtt(&arena,0x100000,zero.gpu-4096),None);
    assert_eq!(walk_ppgtt(&arena,0x100000,zero.gpu+zero.bytes),None);
    // Rebuild the unpublished replacement without the allocation: the old
    // writable payload must not survive, including across a PT boundary.
    assert_eq!(ppgtt::build_with_zero(&mut arena,0x100000,&[],Some(zero)),Ok(5));
    for offset in (0..zero.bytes).step_by(4096){
        assert_eq!(walk_ppgtt(&arena,0x100000,zero.gpu+offset),Some(zero.page_dma|0x19));
    }
}

#[test]
fn ppgtt_full_zero_tables_share_backing_until_an_explicit_mapping_splits_one(){
    let zero=ppgtt::ZeroRange{gpu:0,bytes:8<<30,page_dma:0x800000};
    let map=ppgtt::Mapping{gpu:2<<20,dma:0x900000,bytes:4096,writable:true,pat:3};
    let mut arena=vec![0;12*4096];
    assert_eq!(ppgtt::build_with_zero(&mut arena,0x100000,&[map],Some(zero)),Ok(12));
    assert_eq!(walk_ppgtt(&arena,0x100000,map.gpu),Some(map.dma|0x1b));
    for gpu in [0,map.gpu+4096,4<<20,zero.bytes-4096] {
        assert_eq!(walk_ppgtt(&arena,0x100000,gpu),Some(zero.page_dma|0x19));
    }
}

#[test]
fn ppgtt_zero_reservation_rejects_aliases_and_invalid_ranges_before_mutation(){
    let zero=ppgtt::ZeroRange{gpu:0x1fe000,bytes:5*4096,page_dma:0x800000};
    let map=ppgtt::Mapping{gpu:0x1000000,dma:zero.page_dma,bytes:4096,writable:true,pat:3};
    for bad in [ppgtt::ZeroRange{gpu:1,..zero},ppgtt::ZeroRange{gpu:1<<48,..zero},
        ppgtt::ZeroRange{bytes:u64::MAX,..zero},ppgtt::ZeroRange{bytes:0,..zero},
        ppgtt::ZeroRange{page_dma:0,..zero},ppgtt::ZeroRange{page_dma:1<<40,..zero},
        ppgtt::ZeroRange{page_dma:0x101000,..zero},zero]{
        let mut arena=vec![0xaa;8*4096];
        assert!(ppgtt::build_with_zero(&mut arena,0x100000,&[map],Some(bad)).is_err());
        assert!(arena.iter().all(|byte|*byte==0xaa));
    }
    let mut arena=vec![0;4*4096];
    assert_eq!(ppgtt::build_with_zero(&mut arena,0x100000,&[],Some(zero)),Err(ppgtt::Error::Capacity));
    // Highest 48-bit page and highest admitted DMA page remain valid.
    let edge=ppgtt::ZeroRange{gpu:(1<<48)-4096,bytes:4096,page_dma:(1<<40)-4096};
    assert_eq!(ppgtt::build_with_zero(&mut arena,0x100000,&[],Some(edge)),Ok(4));
    assert_eq!(walk_ppgtt(&arena,0x100000,edge.gpu),Some(edge.page_dma|0x19));
}

#[test]
fn intel_topology_uses_sparse_fuses_and_counts_union_once(){
    let limits=hwconfig::Summary{entries:3,max_slices:2,max_dss:8,max_eus_per_dss:16};
    let raw=topology::Raw{gmd:(12<<22)|(74<<14)|4,geometry:0b101,compute:0b110,eu:0x81};
    let t=topology::inspect(0x7d51,raw,limits).unwrap();
    assert_eq!((t.arch,t.release,t.step),(12,74,4));
    assert_eq!((t.geometry_dss,t.compute_dss,t.eu_mask,t.total_eus),(2,2,0xc003,12));
    // Enabled DSS positions need not be a dense prefix or overlap by workload.
    let sparse=topology::Raw{geometry:1<<31,compute:1,eu:1,..raw};
    assert_eq!(topology::inspect(0x7d51,sparse,limits).unwrap().total_eus,4);
    for pair in 0..8 {
        let raw=topology::Raw{geometry:1,compute:1,eu:1<<pair,..raw};
        let t=topology::inspect(0x7d51,raw,limits).unwrap();
        assert_eq!(t.eu_mask,3<<(pair*2));assert_eq!(t.total_eus,2);
    }
}
#[test]
fn intel_topology_rejects_unreadable_empty_and_over_capacity_fuses(){
    let limits=hwconfig::Summary{entries:3,max_slices:2,max_dss:8,max_eus_per_dss:16};
    let raw=topology::Raw{gmd:(12<<22)|(74<<14),geometry:255,compute:255,eu:255};
    assert_eq!(topology::inspect(0x7d52,raw,limits),Err(topology::Error::Identity));
    for broken in [topology::Raw{gmd:u32::MAX,..raw},topology::Raw{geometry:u32::MAX,..raw},
        topology::Raw{compute:u32::MAX,..raw},topology::Raw{eu:u32::MAX,..raw}]{
        assert_eq!(topology::inspect(0x7d51,broken,limits),Err(topology::Error::Unreadable));
    }
    for broken in [topology::Raw{geometry:0,..raw},topology::Raw{compute:0,..raw},topology::Raw{eu:0,..raw}]{
        assert_eq!(topology::inspect(0x7d51,broken,limits),Err(topology::Error::Empty));
    }
    for limits in [hwconfig::Summary{max_slices:0,..limits},hwconfig::Summary{max_dss:1,..limits},
        hwconfig::Summary{max_eus_per_dss:8,..limits},hwconfig::Summary{max_dss:4,..limits}]{
        assert_eq!(topology::inspect(0x7d51,raw,limits),Err(topology::Error::Capacity));
    }
}
#[path = "../../../kernel/src/intel/intel_guc_ct_setup.rs"]
mod ct_setup;
use ct_setup as intel_guc_ct_setup;
use ct as intel_guc_transport;
#[path = "../../../kernel/src/intel/intel_guc_ct.rs"]
mod ct_queue;

struct CtModel{ram:Vec<u32>,writes:Vec<(usize,u32)>,notifications:usize,reply:Option<(u16,u32)>,clock:u64,tick:u64,fail_write:Option<usize>}
impl CtModel{
    fn new(reply:Option<(u16,u32)>)->Self{Self{ram:vec![0;ct_setup::BYTES/4],writes:Vec::new(),notifications:0,reply,clock:0,tick:1,fail_write:None}}
}
impl ct_queue::Io for CtModel{
    type Error=();
    fn read(&mut self,offset:usize)->Result<u32,()>{Ok(self.ram[offset/4])}
    fn write(&mut self,offset:usize,value:u32)->Result<(),()>{if self.fail_write==Some(offset){return Err(());}self.writes.push((offset,value));self.ram[offset/4]=value;Ok(())}
    fn publish(&mut self){self.writes.push((usize::MAX,0));}
    fn notify(&mut self)->Result<(),()>{
        self.notifications+=1;
        // Device consumes the packet only after published tail and doorbell.
        let tail=self.ram[1];self.ram[0]=tail;
        if let Some((fence,hxg))=self.reply {
            let head=self.ram[(ct_setup::G2H_DESCRIPTOR+4)/4] as usize;
            self.ram[ct_setup::G2H_RING/4+head]=(u32::from(fence)<<16)|1;
            self.ram[ct_setup::G2H_RING/4+(head+1)%4096]=hxg;
            self.ram[(ct_setup::G2H_DESCRIPTOR+4)/4]=((head+2)%4096) as u32;
        }
        Ok(())
    }
    fn now_ns(&mut self)->u64{let now=self.clock;self.clock=self.clock.wrapping_add(self.tick);now}
    fn relax(&mut self){}
}
fn ct_exchange(q:&mut ct_queue::Queue,io:&mut CtModel)->Result<ct::Reply,ct_queue::Error<()>>{
    q.request(io,0x1000,&[0x12345678],&mut vec![0;1024],&mut vec![0;4096],&mut [0;256])
}
#[test]
fn ctb_live_exchange_orders_publication_and_matches_fenced_failure(){
    let mut io=CtModel::new(Some((1,0xe0000007)));let mut queue=ct_queue::Queue::registered();
    let reply=ct_exchange(&mut queue,&mut io).unwrap();
    assert_eq!((reply.fence,reply.kind,reply.data,reply.next_head),(1,ReplyKind::Failure,7,2));
    assert_eq!(io.writes,vec![(0x1000,0x10002),(0x1004,0x1000),(0x1008,0x12345678),
        (usize::MAX,0),(4,3),(usize::MAX,0),(usize::MAX,0),(0x800,2),(usize::MAX,0)]);
    io.reply=Some((2,0xf0001234));
    let second=ct_exchange(&mut queue,&mut io).unwrap();
    assert_eq!((second.fence,second.kind,second.data),(2,ReplyKind::Success,0x1234));
    assert_eq!(io.ram[1],6);assert_eq!(io.ram[0x800/4],4);
}
#[test]
fn ctb_unknown_fence_and_corrupt_descriptor_poison_without_consumption(){
    let mut io=CtModel::new(Some((9,0xf0000000)));let mut queue=ct_queue::Queue::registered();
    assert_eq!(ct_exchange(&mut queue,&mut io),Err(ct_queue::Error::Fence{expected:1,observed:9}));
    assert_eq!(io.ram[0x800/4],0);
    assert_eq!(ct_exchange(&mut queue,&mut io),Err(ct_queue::Error::Poisoned));assert_eq!(io.notifications,1);
    for (offset,value) in [(0,1024),(4,1),(8,1),(0x800,1),(0x804,4096),(0x808,1)]{
        let mut io=CtModel::new(None);io.ram[offset/4]=value;let mut q=ct_queue::Queue::registered();
        assert!(matches!(ct_exchange(&mut q,&mut io),Err(ct_queue::Error::Wire(_))));
        let count=io.notifications;
        assert_eq!(ct_exchange(&mut q,&mut io),Err(ct_queue::Error::Poisoned));assert_eq!(io.notifications,count);
    }
}
#[test]
fn ctb_stalled_and_backward_clocks_are_bounded_and_never_replay(){
    for tick in [0,500_000_000,u64::MAX]{
        let mut io=CtModel::new(None);io.tick=tick;let mut q=ct_queue::Queue::registered();
        assert!(matches!(ct_exchange(&mut q,&mut io),Err(ct_queue::Error::Timeout|ct_queue::Error::Clock)));
        assert_eq!(ct_exchange(&mut q,&mut io),Err(ct_queue::Error::Poisoned));assert_eq!(io.notifications,1);
    }
}
#[test]
fn ctb_timeout_uses_elapsed_time_on_a_running_clock() {
    let mut io = CtModel::new(None);
    io.tick = 900;
    let started = io.clock;
    let mut queue = ct_queue::Queue::registered();
    assert_eq!(ct_exchange(&mut queue, &mut io), Err(ct_queue::Error::Timeout));
    assert!(io.clock - started >= 1_000_000_000);
    assert_eq!(io.notifications, 1);
}
#[test]
fn ctb_wraps_both_rings_and_returns_retry_without_implicit_resubmission(){
    let mut io=CtModel::new(None);let mut q=ct_queue::Queue::registered();
    for fence in 1..=2200{
        io.reply=Some((fence,0xd0000001));
        let reply=ct_exchange(&mut q,&mut io).unwrap();
        assert_eq!((reply.fence,reply.kind),(fence,ReplyKind::Retry));
        assert_eq!(io.ram[1],(u32::from(fence)*3)%1024);
        assert_eq!(io.ram[0x800/4],(u32::from(fence)*2)%4096);
        assert_eq!(io.notifications,usize::from(fence));
    }
}
#[test]
fn ctb_partial_publication_and_release_errors_poison_the_owner(){
    for offset in [0x1000,0x1004,0x1008,4,0x800]{
        let mut io=CtModel::new(Some((1,0xf0000000)));io.fail_write=Some(offset);
        let mut q=ct_queue::Queue::registered();
        assert_eq!(ct_exchange(&mut q,&mut io),Err(ct_queue::Error::Io(())));
        let writes=io.writes.len();let notifications=io.notifications;
        io.fail_write=None;
        assert_eq!(ct_exchange(&mut q,&mut io),Err(ct_queue::Error::Poisoned));
        assert_eq!(io.writes.len(),writes);assert_eq!(io.notifications,notifications);
    }
}

#[test]
fn ctb_registration_wire_order_and_byte_sizes() {
    let mut sent=Vec::new();
    assert_eq!(ct_setup::enable(ct_setup::GGTT,ct_setup::BYTES,|words|{
        sent.push(words.to_vec());Ok::<_,()>(if words[0]==0x4509 {0}else{1})
    }),Ok(()));
    assert_eq!(sent,vec![
        vec![0x508,0x09060002,0x06000800,0],
        vec![0x508,0x09050002,0x06002000,0],
        vec![0x508,0x09070001,0x4000,0],
        vec![0x508,0x09030002,0x06000000,0],
        vec![0x508,0x09020002,0x06001000,0],
        vec![0x508,0x09040001,0x1000,0],vec![0x4509,1],
    ]);
}

#[test]
fn ctb_registration_rejects_layout_before_any_firmware_request() {
    for (base,bytes) in [(0,ct_setup::BYTES),(1,ct_setup::BYTES),
        (ct_setup::GGTT,ct_setup::BYTES-1),(0xffffb000,ct_setup::BYTES),
        (u64::MAX-4095,ct_setup::BYTES)] {
        assert_eq!(ct_setup::enable(base,bytes,|_|->Result<u32,()>{panic!("invalid layout sent")}),
            Err(ct_setup::Error::Layout));
    }
}

#[test]
fn ctb_registration_stops_at_every_failure_without_replay_or_enable() {
    for failed in 0..7 {
        for wrong in [0,1,2,u32::MAX] {
            if wrong==if failed==6 {0}else{1} {continue;}
            let mut calls=0;
            let result=ct_setup::enable(ct_setup::GGTT,ct_setup::BYTES,|_|{
                let step=calls;calls+=1;
                Ok::<_,()>(if step==failed {wrong}else{1})
            });
            assert_eq!(result,Err(ct_setup::Error::Response{step:failed,observed:wrong}));
            assert_eq!(calls,failed+1);
        }
        let mut calls=0;
        let result=ct_setup::enable(ct_setup::GGTT,ct_setup::BYTES,|_|{
            let step=calls;calls+=1;if step==failed {Err(17)}else{Ok(1)}
        });
        assert_eq!(result,Err(ct_setup::Error::Request{step:failed,error:17}));
        assert_eq!(calls,failed+1);
    }
}

#[test]
fn hwconfig_validates_lengths_capacities_and_unknown_keys() {
    let encode=|words:&[u32]|words.iter().flat_map(|w|w.to_le_bytes()).collect::<Vec<u8>>();
    assert!(boot::LOG_BASE+boot::LOG_BYTES as u64<=hwconfig::GGTT);
    assert!(hwconfig::GGTT+hwconfig::MAX_BYTES as u64<=lrc::GGTT);
    let words=[1,1,1,99,2,0x1234,0x5678,2,1,8,3,1,16];
    let bytes=encode(&words);
    assert_eq!(hwconfig::inspect(&bytes),Ok(hwconfig::Summary{entries:4,max_slices:1,max_dss:8,max_eus_per_dss:16}));
    for length in 0..bytes.len(){assert!(hwconfig::inspect(&bytes[..length]).is_err());}
    for bad in [&[1,0][..],&[0,1,5][..],&[1,u32::MAX,5][..],&[1,1,0][..],
                &[1,2,1,1][..],&[1,1,1,1,1,1][..]] {
        assert!(hwconfig::inspect(&encode(bad)).is_err());
    }
    let mut duplicate=bytes.clone();duplicate.extend_from_slice(&encode(&[2,1,8]));
    assert_eq!(hwconfig::inspect(&duplicate),Err(hwconfig::Error::Duplicate));
    assert_eq!(hwconfig::inspect(&vec![0;hwconfig::MAX_BYTES+4]),Err(hwconfig::Error::Size));
}

struct MmioBus { responses:std::collections::VecDeque<u32>, triggered:bool,
    writes:Vec<(u32,u32)>, now:u64, step:u64, published:bool, fail:bool }
impl MmioBus {
    fn new(responses:&[u32])->Self{Self{responses:responses.iter().copied().collect(),
        triggered:false,writes:vec![],now:0,step:1_000_000,published:false,fail:false}}
}
impl upload::Bus for MmioBus {
    type Fault=();
    fn read(&mut self,r:u32)->Result<u32,()>{
        if self.fail{return Err(());}
        Ok(if self.triggered && matches!(r, mmio::BASE | 0x190310) {self.responses.pop_front().unwrap_or(0)} else {0})
    }
    fn write(&mut self,r:u32,v:u32)->Result<(),()>{
        if self.fail{return Err(());}
        if matches!(r, mmio::BASE | 0x190310) {self.triggered=false;self.published=false;}
        if matches!(r, mmio::NOTIFY | 0x190304) {assert!(self.published);assert_eq!(v,1);self.triggered=true;}
        self.writes.push((r,v));Ok(())
    }
    fn publish(&mut self){self.published=true;}
    fn now_ns(&mut self)->u64{let now=self.now;self.now=self.now.wrapping_add(self.step);now}
    fn relax(&mut self){}
}

#[test]
fn media_ct_enable_uses_gt1_scratch_and_doorbell() {
    let mut bus = MmioBus::new(&[0xf0000000]);
    assert_eq!(mmio::media_request(&mut bus, &[0x4509, 1]), Ok(0));
    assert_eq!(bus.writes, [(0x190310, 0x4509), (0x190314, 1), (0x190304, 1)]);
}

#[test]
fn mmio_busy_retry_and_success_use_one_bounded_transaction() {
    let mut bus=MmioBus::new(&[0,0xb0000000,0xd0000001,0xf0001234]);
    assert_eq!(mmio::request(&mut bus,&[0x4100,0,0,0]),Ok(0x1234));
    let once=vec![(mmio::BASE,0x4100),(mmio::BASE+4,0),(mmio::BASE+8,0),(mmio::BASE+12,0),(mmio::NOTIFY,1)];
    assert_eq!(bus.writes,[once.clone(),once].concat());
    let mut bus=MmioBus::new(&[0xd0000000;3]);
    assert_eq!(mmio::request(&mut bus,&[0x4509,1]),Err(mmio::Error::RetryLimit));
    assert_eq!(bus.writes.iter().filter(|(r,_)|*r==mmio::NOTIFY).count(),3);
}

#[test]
fn mmio_rejects_corrupt_ownership_and_never_replays_unknown_outcome() {
    for reply in [0x80000000,0x90000000,0xa0000000,0xc0000000] {
        let mut bus=MmioBus::new(&[reply]);
        assert_eq!(mmio::request(&mut bus,&[0x4100]),Err(mmio::Error::Protocol{header:reply}));
    }
    let mut bus=MmioBus::new(&[0xb0000000,0]);
    assert_eq!(mmio::request(&mut bus,&[0x4100]),Err(mmio::Error::Protocol{header:0}));
    let mut bus=MmioBus::new(&[0xe0010002]);
    assert_eq!(mmio::request(&mut bus,&[0x4100]),Err(mmio::Error::Rejected{header:0xe0010002}));
    for step in [0,1_000_000] {
        let mut bus=MmioBus::new(&[]);bus.step=step;
        assert_eq!(mmio::request(&mut bus,&[0x4100]),Err(mmio::Error::Timeout{last:0}));
        assert_eq!(bus.writes.len(),2);
    }
    let mut bus=MmioBus::new(&[]);bus.now=u64::MAX;bus.step=1;
    assert_eq!(mmio::request(&mut bus,&[0x4100]),Err(mmio::Error::Clock));
    let mut bus=MmioBus::new(&[]);bus.fail=true;
    assert_eq!(mmio::request(&mut bus,&[0x4100]),Err(mmio::Error::Io(())));
    for words in [&[][..],&[0;5][..],&[0x80004100][..],&[0x20004100][..]] {
        let mut bus=MmioBus::new(&[]);
        assert_eq!(mmio::request(&mut bus,words),Err(mmio::Error::Request));
        assert!(bus.writes.is_empty());
    }
}

#[test]
fn discovery_ads_contains_only_owned_pointers_and_no_engines() {
    let mut data=vec![0xaa;boot::ads_bytes(0x801000).unwrap()];
    boot::initialize_ads(&mut data,boot::ADS_BASE,0x801000,16).unwrap();
    let word=|offset|u32::from_le_bytes(data[offset..offset+4].try_into().unwrap());
    assert_eq!(word(4100),0x030011dc);
    assert_eq!(word(4104),0x0300123c);
    assert_eq!(word(4244),0x03006000);
    assert_eq!(word(4636),500_000);
    assert_eq!(word(4640),1);
    assert_eq!(word(4644),15);
    assert_eq!(word(4648),1);
    assert!(data[..4096].iter().all(|b|*b==0));
    assert!(data[4668..5180].iter().all(|b|*b==32));
    assert!(data[5180..5244].iter().all(|b|*b==0));
    assert_eq!(word(5252),16);
    assert!(data[boot::PRIVATE..].iter().all(|b|*b==0));
    assert_eq!(data.len(),0x807000);
}

#[test]
fn invalid_discovery_ads_leaves_buffer_untouched() {
    for (base,private,doorbells) in [(1,4096,1),(u64::MAX-4095,4096,1),
        (0x1000,0,1),(0x1000,4097,1),(0x1000,4096,0),(0x1000,4096,257)] {
        let mut data=vec![0xaa;boot::PRIVATE+4096];
        assert!(boot::initialize_ads(&mut data,base,private,doorbells).is_err());
        assert!(data.iter().all(|b|*b==0xaa));
    }
    for private in [0,1,4095,4097,u32::MAX,33*1024*1024] {
        assert_eq!(boot::ads_bytes(private),Err(boot::Error::Size));
    }
}

#[test]
fn boot_parameters_preserve_reserved_words_and_reject_aliases() {
    let p=boot::parameters(boot::ADS_BASE,0x807000,boot::LOG_BASE,0x7d51,3).unwrap();
    assert_eq!(p[..6],[0x04000003,0x00410000,0,0,0x6000,0x7d510003]);
    assert!(p[6..].iter().all(|v|*v==0));
    for (a,n,l,id,rev) in [(boot::ADS_BASE,0x807000,boot::ADS_BASE,0x7d51,3),
        (boot::ADS_BASE,4096,boot::LOG_BASE,0x7d51,3),
        (boot::ADS_BASE,0x807000,0xfffff000,0x7d51,3),
        (boot::ADS_BASE,0x807000,boot::LOG_BASE,0x1234,3),
        (boot::ADS_BASE,0x807000,boot::LOG_BASE,0x7d51,0)] {
        assert!(boot::parameters(a,n,l,id,rev).is_err());
    }
}

#[test]
fn mtl_pat_and_mocs_arbitrate_firmware_and_release_on_write_failure() {
    struct PatBus { now:u64, available:bool, locked:bool, fail:u32, writes:Vec<(u32,u32)> }
    impl upload::Bus for PatBus {
        type Fault=();
        fn read(&mut self,r:u32)->Result<u32,()>{
            assert_eq!(r,0xfd0);
            if self.available {assert!(!self.locked);self.locked=true;Ok(1)} else {Ok(0)}
        }
        fn write(&mut self,r:u32,v:u32)->Result<(),()>{
            if !(0x4000..0x4040).contains(&r){assert!(self.locked);}
            if r==self.fail{return Err(());}
            self.writes.push((r,v));
            if r==0xfd0 {assert_eq!(v,1);self.locked=false;}
            Ok(())
        }
        fn publish(&mut self){assert!(self.locked);}
        fn now_ns(&mut self)->u64 {self.now+=1_000_000;self.now}
        fn relax(&mut self){}
    }
    let fresh=|available,fail|PatBus{now:0,available,locked:false,fail,writes:vec![]};
    let mut bus=fresh(true,0);
    gt::setup_pat(&mut bus).unwrap();
    assert_eq!(bus.writes,vec![(0xfd4,1<<31),(0x4800,0),(0x4804,4),(0x4808,12),(0x480c,2),(0x4810,3),(0xfd0,1)]);
    assert!(!bus.locked);
    for fail in [0xfd4,0x4800,0x4804,0x4808,0x480c,0x4810] {
        let mut bus=fresh(true,fail);
        assert_eq!(gt::setup_pat(&mut bus),Err(gt::Error::Io(())));
        assert!(!bus.locked);
        assert_eq!(bus.writes.last(),Some(&(0xfd0,1)));
    }
    let mut bus=fresh(false,0);
    assert_eq!(gt::setup_pat(&mut bus),Err(gt::Error::SemaphoreTimeout));
    assert!(bus.writes.is_empty());
    let mut bus=fresh(true,0);
    gt::setup_mocs(&mut bus).unwrap();
    let global:Vec<_>=bus.writes.iter().filter(|(r,_)|(0x4000..0x4040).contains(r)).copied().collect();
    assert_eq!(global.len(),16);
    for (i,(address,value)) in global.into_iter().enumerate(){
        let expected=match i{0=>0,3|5|7|9=>0x10c,14=>0x104,_=>0x100};
        assert_eq!((address,value),(0x4000+i as u32*4,expected));
    }
    let entries=[0xb0u32,0xb0,0x90,0x90,0xd0,0xd0,0x10,0x10,0x50,0x50,0xb0,0xb0,0xb0,0xb0,0xb0,0x50];
    assert_eq!(bus.writes[0],(0xfd4,1<<31));
    for pair in 0..8 {assert_eq!(bus.writes[17+pair],(0xb020+pair as u32*4,entries[pair*2]|entries[pair*2+1]<<16));}
    assert_eq!(bus.writes.last(),Some(&(0xfd0,1)));assert!(!bus.locked);
    for fail in (0x4000..0x4040).step_by(4).chain((0xb020..0xb040).step_by(4)).chain([0xfd4]){
        let mut bus=fresh(true,fail);
        assert_eq!(gt::setup_mocs(&mut bus),Err(gt::Error::Io(())));assert!(!bus.locked);
        assert_eq!(bus.writes.last(),Some(&(0xfd0,1)));
    }
}

#[test]
fn ggtt_boot_replaces_inherited_entries_before_invalidation() {
    use ggtt::{Geometry, Mapping, TableBus, InstallError, Error};
    struct Table { entries: Vec<u64>, writes: usize, fail: usize, published: bool, invalidated: bool }
    impl TableBus for Table {
        type Fault = ();
        fn write_pte(&mut self, offset: u64, pte: u64) -> Result<(), ()> {
            assert!(!self.published);
            if self.writes == self.fail { return Err(()); }
            self.writes += 1;
            assert_eq!(offset % 8, 0);
            self.entries[((offset - ggtt::TABLE_OFFSET) / 8) as usize] = pte;
            Ok(())
        }
        fn publish(&mut self) { self.published = true; }
        fn invalidate_boot_guc(&mut self) -> Result<(), ()> {
            assert!(self.published); self.invalidated = true; Ok(())
        }
    }
    let g = Geometry::decode(0x40, 16 << 20).unwrap();
    let entries = (g.table_bytes() / 8) as usize;
    let fresh = |fail| Table { entries: vec![0xdeadbeef; entries], writes: 0, fail,
                              published: false, invalidated: false };
    let mapping = Mapping { gpu: 4096, dma: 8192, bytes: 8192, pat: 2 };
    let mut table = fresh(usize::MAX);
    ggtt::install_boot(&mut table, g, 4096, 2, &[mapping]).unwrap();
    assert!(table.invalidated);
    assert_eq!(table.writes, entries + 2);
    for (index, pte) in table.entries.iter().enumerate() {
        let address = match index { 1 => 8192, 2 => 12288, _ => 4096 };
        assert_eq!(*pte, address | 1 | (2 << 52));
    }
    for scratch in [None, Some(4096)] {
        let mut live=fresh(usize::MAX);
        ggtt::write_range(&mut live,g,mapping,scratch).unwrap();
        assert!(live.published && !live.invalidated);
        assert_eq!(live.writes,2);
        assert_eq!(live.entries[0],0xdeadbeef);
        assert_eq!(live.entries[3],0xdeadbeef);
        for (index,dma) in [8192,12288].into_iter().enumerate() {
            assert_eq!(live.entries[index+1],ggtt::system_pte(scratch.unwrap_or(dma),2).unwrap());
        }
    }
    for fail in [0, entries - 1, entries, entries + 1] {
        let mut table = fresh(fail);
        assert_eq!(ggtt::install_boot(&mut table, g, 4096, 2, &[mapping]), Err(InstallError::Io(())));
        assert!(!table.published && !table.invalidated);
    }
    let mut table = fresh(usize::MAX);
    assert_eq!(ggtt::install_boot(&mut table, g, 8192, 2, &[mapping]), Err(InstallError::Layout(Error::Overlap)));
    assert_eq!(table.writes, 0);
    let bad = Mapping { gpu: g.address_bytes(), ..mapping };
    assert_eq!(ggtt::install_boot(&mut table, g, 4096, 2, &[mapping, bad]), Err(InstallError::Layout(Error::Range)));
    assert_eq!(table.writes, 0);
}

#[test]
fn ggtt_geometry_and_last_entry_fit_the_mmio_aperture() {
    for code in 0..4 {
        for other_bits in [0, 0xff3f] {
            let result = ggtt::Geometry::decode((code << 6) | other_bits, 16 << 20);
            if code == 0 { assert_eq!(result, Err(ggtt::Error::Geometry)); continue; }
            let g = result.unwrap();
            assert_eq!(g.table_bytes(), (1 << code) << 20);
            assert_eq!(g.entry_offset(g.address_bytes() - 4096), Ok(ggtt::TABLE_OFFSET + g.table_bytes() - 8));
            assert_eq!(g.entry_offset(g.address_bytes()), Err(ggtt::Error::Range));
            assert_eq!(g.entry_offset(1), Err(ggtt::Error::Range));
        }
    }
    for bytes in [0, 8 << 20, (16 << 20) - 1, 32 << 20, u64::MAX] {
        assert_eq!(ggtt::Geometry::decode(0xc0, bytes), Err(ggtt::Error::Geometry));
    }
}

#[test]
fn ggtt_system_pte_rejects_address_truncation_and_local_memory() {
    for address in [0, 4096, (1 << 40) - 4096, (1 << 46) - 4096] {
        for pat in 0..4 {
            let pte = ggtt::system_pte(address, pat).unwrap();
            assert_eq!(pte & ((1 << 46) - 4096), address);
            assert_eq!(pte & 0xfff, 1);
            assert_eq!(pte >> 52, pat as u64);
        }
    }
    for bit in (0..12).chain(46..64) {
        assert_eq!(ggtt::system_pte(1 << bit, 0), Err(ggtt::Error::Address));
    }
    for pat in 4..=255 { assert_eq!(ggtt::system_pte(4096, pat), Err(ggtt::Error::Pat)); }
}

#[test]
fn ggtt_batch_rejects_overflow_overlap_and_guard_page() {
    use ggtt::{Error, Mapping, validate};
    let g = ggtt::Geometry::decode(0xc0, 16 << 20).unwrap();
    let a = Mapping { gpu: 4096, dma: 8192, bytes: 8192, pat: 2 };
    let b = Mapping { gpu: 12288, dma: 16384, bytes: 4096, pat: 3 };
    assert_eq!(validate(g, &[a, b]), Ok(()));
    assert_eq!(validate(g, &[b, a]), Ok(()));
    for bad in [Mapping { gpu: 8192, ..b }, Mapping { dma: 12288, ..b }] {
        assert_eq!(validate(g, &[a, bad]), Err(Error::Overlap));
        assert_eq!(validate(g, &[bad, a]), Err(Error::Overlap));
    }
    for bad in [Mapping { gpu: 0, ..a }, Mapping { bytes: 0, ..a },
                Mapping { bytes: 4097, ..a }, Mapping { gpu: g.address_bytes() - 4096, ..a },
                Mapping { bytes: u64::MAX - 4095, ..a }] {
        assert_eq!(validate(g, &[bad]), Err(Error::Range));
    }
    assert_eq!(validate(g, &[Mapping { dma: (1 << 46) - 4096, ..a }]), Err(Error::Address));
    assert_eq!(validate(g, &[Mapping { gpu: g.address_bytes() - 4096, dma: (1 << 46) - 4096, bytes: 4096, pat: 0 }]), Ok(()));
}

struct WakeBus {registers:(u32,u32),request:u32,now:u64,stuck:bool,fail_read:bool,writes:Vec<(u32,u32)>,reads:usize}
impl upload::Bus for WakeBus {
    type Fault=();
    fn read(&mut self,r:u32)->Result<u32,()> {
        if r==self.registers.1 {return Ok(if self.stuck{0}else{self.request});}
        assert_eq!(self.request&1,1,"register access without acknowledged wake");
        self.reads+=1;
        if self.fail_read {return Err(());}
        Ok(r)
    }
    fn write(&mut self,r:u32,v:u32)->Result<(),()> {
        assert_eq!(r,self.registers.0);assert_eq!(v>>16,1);
        self.writes.push((r,v));self.request=(self.request&!1)|(v&1);Ok(())
    }
    fn publish(&mut self){}
    fn now_ns(&mut self)->u64{self.now+=1_000_000;self.now}
    fn relax(&mut self){}
}
fn wake_bus()->WakeBus{WakeBus{registers:(gt::REQUEST,gt::ACK),request:0x80,now:0,stuck:false,fail_read:false,writes:vec![],reads:0}}
#[test]
fn media_pat_programs_tile_local_entries_without_multicast() {
    let mut bus = MmioBus::new(&[]);
    gt::program_pat(&mut bus).unwrap();
    let physical: Vec<_> = bus.writes.into_iter()
        .map(|(register, value)| (gt::Tile::Media.register(register), value))
        .collect();
    assert_eq!(physical, [(0x384800, 0), (0x384804, 4), (0x384808, 12),
                          (0x38480c, 2), (0x384810, 3)]);
}

#[test]
fn media_guc_rebases_only_the_gsi_register_window() {
    for offset in [gt::REQUEST, gt::ACK, 0xc314, 0x3fffc] {
        assert_eq!(gt::Tile::Media.register(offset), 0x380000 + offset);
        assert_eq!(gt::Tile::Render.register(offset), offset);
    }
    for offset in [0x40000, 0x13816c, 0x1c0000] {
        assert_eq!(gt::Tile::Media.register(offset), offset);
    }
}

#[test]
fn intel_forcewake_preserves_other_agents_and_releases_after_register_reads() {
    let mut bus=wake_bus();
    assert_eq!(gt::inspect(&mut bus),Ok(gt::Snapshot{status:0xc000,wopcm_size:0xc050,wopcm_offset:0xc340,dma_control:0xc314}));
    assert_eq!(bus.writes,vec![(gt::REQUEST,0x10000),(gt::REQUEST,0x10001),(gt::REQUEST,0x10000)]);
    assert_eq!(bus.request,0x80);assert_eq!(bus.reads,4);
}
#[test]
fn video_progress_snapshot_releases_vdbox_forcewake() {
    let mut bus=wake_bus();
    bus.registers=(0xa540,0xd50);
    assert_eq!(gt::vcs_progress(&mut bus).unwrap(),
        [0x1c0030,0x1c0034,0x1c0038,0x1c0074,0x1c005c,0x1c0068]);
    assert_eq!(bus.request,0x80);
    assert_eq!(bus.reads,6);
}
#[test]
fn render_wake_remains_held_across_queue_operations() {
    let mut bus=wake_bus();
    let wake=gt::RenderWake::acquire(&mut bus).unwrap();
    for _ in 0..2 {
        gt::RenderWake::with(Some(&wake),&mut bus,|bus|{
            assert_eq!(bus.request,0x81);
            Ok(())
        }).unwrap();
    }
    wake.release(&mut bus).unwrap();
    assert_eq!(bus.request,0x80);
    assert_eq!(bus.writes,[(gt::REQUEST,0x10001),(gt::REQUEST,0x10000)]);

    let mut bus=wake_bus();bus.stuck=true;
    assert!(matches!(gt::RenderWake::acquire(&mut bus),Err(gt::Error::Timeout{..})));
    assert_eq!(bus.request,0x80);
}
#[test]
fn intel_forcewake_timeout_and_read_failure_release_without_dma() {
    let mut bus=wake_bus();bus.stuck=true;
    assert_eq!(gt::inspect(&mut bus),Err(gt::Error::Timeout{ack:0}));
    assert_eq!(bus.reads,0);assert_eq!(bus.request,0x80);
    let mut bus=wake_bus();bus.fail_read=true;
    assert_eq!(gt::inspect(&mut bus),Err(gt::Error::Io(())));
    assert_eq!(bus.reads,1);assert_eq!(bus.request,0x80);
}

fn intel_inventory() -> Vec<aluminos_pci::Function> {
    use aluminos_pci::*;
    struct Config([u8; 256]);
    impl ConfigRead for Config {
        type Error = ();
        fn read(&mut self, address: Address, offset: usize, width: Width) -> Result<u32, ()> {
            if (address.bus,address.device(),address.function()) != (0,6,0) { return Ok(u32::MAX); }
            Ok((0..width.bytes()).fold(0,|value,i|value | (u32::from(self.0[offset+i]) << (i*8))))
        }
    }
    let mut config=Config([0;256]);
    config.0[..4].copy_from_slice(&0x7d518086u32.to_le_bytes());
    config.0[0x0b]=3;
    let windows=[BusWindow::new(0,0).unwrap()];
    let roots=[Root::new(0,0,&windows).unwrap()];
    let mut out=Vec::new();
    enumerate(&mut config,&roots,Limits::default(),|f|out.push(*f)).unwrap();
    out
}

#[test]
fn modern_intel_admission_requires_exact_endpoint_and_unique_identity() {
    let inventory=intel_inventory();
    assert_eq!(inventory.len(),1);
    assert!(gpu::discover(&inventory).is_some());
    let mut physical = inventory[0];
    physical.address = aluminos_pci::Address::new(0,0,2,0).unwrap();
    assert!(gpu::discover(&[physical]).is_some());
    assert!(gpu::discover(&[]).is_none());
    assert!(gpu::discover(&[inventory[0],inventory[0]]).is_none());
    for mutation in 0..11 {
        let mut function=inventory[0];
        match mutation {
            0=>function.vendor_id=0x10de,
            1=>function.device_id=0x1234,
            2=>function.class=2,
            3=>function.subclass=2,
            4=>function.programming_interface=1,
            5=>function.header_type=1,
            6=>function.multifunction=true,
            7=>function.bar_count=2,
            8=>function.address=aluminos_pci::Address::new(0,0,6,1).unwrap(),
            9=>function.address=aluminos_pci::Address::new(0,1,6,0).unwrap(),
            10=>function.address=aluminos_pci::Address::new(1,0,6,0).unwrap(),
            _=>unreachable!(),
        }
        assert!(gpu::discover(&[function]).is_none(),"mutation {mutation}");
    }
}

#[test]
fn intel_endpoint_admission_requires_qualified_hardware() {
    assert!(q35::intel_endpoint(0,6,0,0x7d518086));
    for (bus,device,function,id) in [(0,32,0,0x7d518086),(1,6,0,0x7d518086),
        (0,6,1,0x7d518086),(0,6,0,0x253110de),(0,6,0,0x10521af4)] {
        assert!(!q35::intel_endpoint(bus,device,function,id));
    }
    assert!(q35::ui_emulated_endpoint(0,0x10501af4));
    assert!(!q35::ui_emulated_endpoint(1,0x10501af4));
    assert!(!q35::ui_emulated_endpoint(0,0x7d518086));
    assert!(!q35::vfio_endpoint(0,0,0x7d518086));
}

fn css_fixture(full: bool) -> Vec<u8> {
    // Small synthetic image using the observed CSS schema, not a firmware dump.
    let mut bytes = vec![0; if full { 229*4 } else { 128+16+384 }];
    for (index, value) in [(0, 6u32), (1, 225), (2, 0x10000), (4, 0x8086),
        (6, 229), (7, 96), (8, 96), (9, 1), (16, firmware::VERSION),
        (17, firmware::SUBMISSION_VERSION), (30, 0x801000)] {
        bytes[index*4..index*4+4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

#[test]
fn css_upload_excludes_rsa_and_optional_fields() {
    for full in [false, true] {
        assert_eq!(firmware::inspect(&css_fixture(full)).unwrap(), firmware::Image {
            upload: 0..144, signature: 144..528, private_bytes: 0x801000,
        });
    }
}

#[test]
fn css_rejects_every_truncation_and_partial_optional_data() {
    let bytes = css_fixture(true);
    for end in 0..bytes.len() {
        if end == 528 { continue; }
        assert!(firmware::inspect(&bytes[..end]).is_err(), "length {end}");
    }
    let mut extra = bytes;
    extra.extend_from_slice(&[0; 4]);
    assert_eq!(firmware::inspect(&extra), Err(firmware::Error::Size));
}

#[test]
fn css_rejects_underflow_overflow_and_unqualified_protocols() {
    for (index, value) in [(0, 0u32), (1, u32::MAX), (2, 0), (4, 0),
        (6, 224), (6, 225), (6, u32::MAX), (7, 0), (8, u32::MAX), (9, 0),
        (16, firmware::VERSION + 1), (17, firmware::SUBMISSION_VERSION + 1)] {
        let mut bytes = css_fixture(false);
        bytes[index*4..index*4+4].copy_from_slice(&value.to_le_bytes());
        assert!(firmware::inspect(&bytes).is_err(), "word {index} value {value:x}");
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Operation { Read(u32), Write(u32, u32), Publish }
struct UploadBus {
    operations: Vec<Operation>, dma: Vec<u32>, status: u32, now: u64,
    step: u64, reverse: bool, fail_write: Option<usize>, writes: usize,
}
impl UploadBus {
    fn ready() -> Self {
        Self { operations: vec![], dma: vec![0, 1, 0], status: 0x8000f0ec,
            now: 0, step: 1_000_000, reverse: false, fail_write: None, writes: 0 }
    }
}
impl upload::Bus for UploadBus {
    type Fault = ();
    fn read(&mut self, register: u32) -> Result<u32, ()> {
        self.operations.push(Operation::Read(register));
        Ok(match register {
            upload::DMA_CTRL => if self.dma.len() > 1 { self.dma.remove(0) } else { self.dma[0] },
            upload::STATUS => self.status,
            0xc068 => 0x40000000,
            _ => panic!("unexpected read {register:x}"),
        })
    }
    fn write(&mut self, register: u32, value: u32) -> Result<(), ()> {
        self.operations.push(Operation::Write(register, value));
        let index = self.writes;
        self.writes += 1;
        if self.fail_write == Some(index) { Err(()) } else { Ok(()) }
    }
    fn publish(&mut self) { self.operations.push(Operation::Publish); }
    fn now_ns(&mut self) -> u64 {
        let now = self.now;
        self.now = if self.reverse { self.now.saturating_sub(self.step) } else { self.now + self.step };
        now
    }
    fn relax(&mut self) {}
}
fn location() -> upload::Location { upload::Location { code: 0x10000, signature: 0x20000, wopcm_bytes: 0x100000 } }

#[test]
fn upload_publishes_disjoint_signature_and_code_before_dma_then_waits_for_boot() {
    use Operation::*;
    let mut bus = UploadBus::ready();
    assert_eq!(upload::transfer(&mut bus, &css_fixture(false), location()), Ok(0x8000f0ec));
    assert_eq!(bus.operations, vec![Read(0xc314), Write(0xc064, 0x8602),
        Write(0x13816c, 1), Read(0xc068), Write(0xc068, 0x40000800),
        Write(0xc200, 0x20000), Write(0xc300, 0x10000), Write(0xc304, 0),
        Write(0xc308, 0x2000), Write(0xc30c, 0x70000), Write(0xc310, 144),
        Publish, Write(0xc314, 0x110011), Read(0xc314), Read(0xc314),
        Write(0xc314, 0x100000), Read(0xc000)]);
}

#[test]
fn upload_rejects_unmapped_or_overlapping_ranges_before_mmio() {
    for bad in [upload::Location { code: 0, ..location() },
        upload::Location { code: 0x10001, ..location() },
        upload::Location { code: u64::MAX, ..location() },
        upload::Location { signature: 1 << 32, ..location() },
        upload::Location { signature: 0x10000, ..location() },
        upload::Location { wopcm_bytes: 8192, ..location() }] {
        let mut bus = UploadBus::ready();
        assert_eq!(upload::transfer(&mut bus, &css_fixture(false), bad), Err(upload::Error::Address));
        assert!(bus.operations.is_empty());
    }
}

#[test]
fn upload_dma_timeout_does_not_claim_boot_or_reset() {
    let mut bus = UploadBus::ready();
    bus.dma = vec![0, 1];
    bus.step = 100_000_000;
    assert_eq!(upload::transfer(&mut bus, &css_fixture(false), location()),
        Err(upload::Error::Timeout { register: upload::DMA_CTRL, last: 1 }));
    assert_eq!(bus.operations.last(), Some(&Operation::Write(upload::DMA_CTRL, 0x100000)));
    assert!(!bus.operations.contains(&Operation::Read(upload::STATUS)));
}

#[test]
fn upload_requires_firmware_ready_and_rejects_authentication_errors() {
    for status in [0x26, 0xa0, 0x4000f000, 0x7400, 0xf0a0] {
        let mut bus = UploadBus::ready(); bus.status = status;
        assert_eq!(upload::transfer(&mut bus, &css_fixture(false), location()), Err(upload::Error::Boot { status }));
    }
    for status in [0, 0xf001, 0xf000, 0xc000f000] {
        let mut bus = UploadBus::ready(); bus.status = status; bus.dma = vec![0]; bus.step = 3_000_000_000;
        assert_eq!(upload::transfer(&mut bus, &css_fixture(false), location()),
            Err(upload::Error::Timeout { register: upload::STATUS, last: status }));
    }
}

#[test]
fn upload_busy_clock_and_mmio_failures_are_bounded() {
    let mut bus = UploadBus::ready(); bus.dma = vec![1];
    assert_eq!(upload::transfer(&mut bus, &css_fixture(false), location()), Err(upload::Error::Busy));
    assert_eq!(bus.operations, vec![Operation::Read(upload::DMA_CTRL)]);
    let mut bus = UploadBus::ready(); bus.now = 10_000_000; bus.reverse = true;
    assert_eq!(upload::transfer(&mut bus, &css_fixture(false), location()), Err(upload::Error::Clock));
    // Every write can fail; no failure may be transformed into a ready result.
    for index in 0..11 {
        let mut bus = UploadBus::ready(); bus.fail_write = Some(index);
        assert_eq!(upload::transfer(&mut bus, &css_fixture(false), location()), Err(upload::Error::Io(())), "write {index}");
    }
    let mut bus = UploadBus::ready(); bus.dma = vec![0, 1]; bus.step = 0;
    assert_eq!(upload::transfer(&mut bus, &css_fixture(false), location()),
        Err(upload::Error::Timeout { register: upload::DMA_CTRL, last: 1 }));
}

#[test]
fn hxg_wire_words_and_capacity_are_exact() {
    let mut packet = [0xcccccccc; MAX_MESSAGE_WORDS];
    assert_eq!(request(&mut packet, 0x1234, 0x4502, 0xabc, &[7, 9], false), Ok(4));
    assert_eq!(&packet[..5], &[0x12340003, 0x0abc4502, 7, 9, 0xcccccccc]);
    assert_eq!(request(&mut packet, 1, 2, 0, &[0; 254], true), Ok(256));
    assert_eq!(&packet[..2], &[0x000100ff, 0x20000002]);
    let before = packet;
    assert_eq!(request(&mut packet, 1, 2, 0, &[0; 255], false), Err(Error::Bounds));
    assert_eq!(request(&mut packet, 1, 2, 4096, &[], false), Err(Error::Header));
    assert_eq!(packet, before);
}

#[test]
fn all_ring_positions_preserve_live_words_and_one_empty_slot() {
    let packet = [0x00070002, 0x20004502, 0x12345678];
    for size in 3..20 {
        for head in 0..size {
            for tail in 0..size {
                let d = Descriptor { head: head as u32, tail: tail as u32, status: 0 };
                let mut ring = vec![0xaaaaaaaa; size];
                let used = (tail + size - head) % size;
                let result = stage(&mut ring, d, tail as u32, &packet);
                if size - used - 1 < packet.len() {
                    assert_eq!(result, Err(Error::Full));
                    assert!(ring.iter().all(|v| *v == 0xaaaaaaaa));
                } else {
                    assert_eq!(result, Ok(((tail + packet.len()) % size) as u32));
                    for i in 0..used { assert_eq!(ring[(head + i) % size], 0xaaaaaaaa); }
                    for i in 0..packet.len() { assert_eq!(ring[(tail + i) % size], packet[i]); }
                }
            }
        }
    }
}

#[test]
fn receive_wrap_and_all_reply_types() {
    for (kind, tag) in [(ReplyKind::Event, 1), (ReplyKind::Busy, 3),
                        (ReplyKind::Retry, 5), (ReplyKind::Failure, 6), (ReplyKind::Success, 7)] {
        let ring = [0x80000000 | (tag << 28) | 0x12345, 0, 0, 0xabcd0001];
        let mut out = [0xcccccccc; 3];
        let r = receive(&ring, Descriptor { head: 3, tail: 1, status: 0 }, 3, &mut out).unwrap().unwrap();
        assert_eq!(r, Reply { fence: 0xabcd, kind, data: 0x12345, words: 2, next_head: 1 });
        assert_eq!(out, [ring[3], ring[0], 0xcccccccc]);
    }
}

#[test]
fn corrupt_peer_messages_do_not_consume_or_copy() {
    for (header, hxg, tail, error) in [
        (0, 0xf0000000, 2, Error::Header),
        (0x101, 0xf0000000, 2, Error::Header),
        (0x1001, 0xf0000000, 2, Error::Header),
        (3, 0xf0000000, 2, Error::Truncated),
        (1, 0x70000000, 2, Error::Header),
        (1, 0xc0000000, 2, Error::Header),
        (2, 0xe0000000, 3, Error::Header),
    ] {
        let mut out = [0xaaaaaaaa; 4];
        assert_eq!(receive(&[header, hxg, 5, 6], Descriptor { head: 0, tail, status: 0 }, 0, &mut out), Err(error));
        assert_eq!(out, [0xaaaaaaaa; 4]);
    }
}

#[test]
fn descriptor_status_bounds_and_ownership_are_enforced() {
    let mut bytes = [0; DESCRIPTOR_BYTES];
    bytes[..4].copy_from_slice(&3u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
    let d = Descriptor::decode(&bytes).unwrap();
    assert_eq!((d.head, d.tail, d.status), (3, 1, 0));
    assert_eq!(Descriptor::decode(&bytes[..63]).unwrap_err(), Error::Bounds);
    let mut out = [0; 4];
    assert_eq!(receive(&[0; 4], d, 0, &mut out), Err(Error::Ownership));
    let mut ring = [0xaaaaaaaa; 4];
    assert_eq!(stage(&mut ring, d, 0, &[1, 0]), Err(Error::Ownership));
    for status in [1, 2, 4, 8, u32::MAX] {
        assert_eq!(receive(&ring, Descriptor { status, ..d }, 3, &mut out), Err(Error::Status));
    }
    assert_eq!(receive(&ring, Descriptor { head: 4, ..d }, 4, &mut out), Err(Error::Geometry));
    assert_eq!(receive(&ring, Descriptor { tail: 4, ..d }, 3, &mut out), Err(Error::Geometry));
    assert_eq!(receive(&[], d, 3, &mut out), Err(Error::Geometry));
    assert_eq!(receive(&ring, Descriptor { head: 1, ..d }, 1, &mut out), Ok(None));
    assert_eq!(ring, [0xaaaaaaaa; 4]);
}

fn schedule_exchange(q:&mut ct_queue::Queue,io:&mut CtModel)->Result<ct::Reply,ct_queue::Error<()>>{
    q.schedule(io,1,&mut vec![0;1024],&mut vec![0;4096],&mut [0;256])
}
fn schedule_model(words:&[u32])->CtModel{
    let mut io=CtModel::new(None);
    io.ram[ct_setup::G2H_RING/4..ct_setup::G2H_RING/4+words.len()].copy_from_slice(words);
    io.ram[(ct_setup::G2H_DESCRIPTOR+4)/4]=words.len() as u32;
    io
}
#[test]
fn ctb_schedule_is_fast_and_matches_event_context_without_fence(){
    let mut io=schedule_model(&[3,0x90001002,1,0]);let mut q=ct_queue::Queue::registered();
    let reply=schedule_exchange(&mut q,&mut io).unwrap();
    assert_eq!((reply.kind,reply.fence,reply.next_head),(ReplyKind::Event,0,4));
    assert_eq!(&io.ram[ct_setup::H2G_RING/4..ct_setup::H2G_RING/4+4],&[0x10003,0x20001001,1,1]);
    assert_eq!(io.ram[ct_setup::G2H_DESCRIPTOR/4],4);
    io.reply=Some((2,0xf0000000));
    assert_eq!(ct_exchange(&mut q,&mut io).unwrap().kind,ReplyKind::Success);
}

#[test]
fn ctb_tlb_invalidation_requires_unique_sequence_and_heavy_flush_wire(){
    let mut io=schedule_model(&[2,0x90007001,1,2,0x90007001,2]);
    let mut q=ct_queue::Queue::registered();
    let mut send=vec![0;1024];let mut recv=vec![0;4096];let mut out=[0;256];
    for (sequence,target,flags) in [(1,ct_queue::TlbTarget::Engines,0x80000000),(2,ct_queue::TlbTarget::GuC,0x80000003)] {
        let (actual,reply)=q.invalidate_tlb(target,&mut io,&mut send,&mut recv,&mut out).unwrap();
        assert_eq!(actual,sequence);
        assert_eq!((reply.kind,reply.data,reply.words,reply.next_head),(ReplyKind::Event,0x7001,3,sequence*3));
        let at=ct_setup::H2G_RING/4+(sequence as usize-1)*4;
        assert_eq!(&io.ram[at..at+4],&[(sequence<<16)|3,0x20007000,sequence,flags]);
    }
    assert_eq!(io.notifications,2);
}

#[test]
fn ctb_tlb_invalid_receipts_and_timeouts_poison_without_replay(){
    for words in [vec![2,0x90007001,0],vec![2,0x90007001,2],vec![2,0x90007000,1],
        vec![3,0x90007001,1,0],vec![1,0x90007001],vec![0x10001,0xf0000000]]{
        let mut io=schedule_model(&words);let mut q=ct_queue::Queue::registered();
        let mut send=vec![0;1024];let mut recv=vec![0;4096];let mut out=[0;256];
        assert!(matches!(q.invalidate_tlb(ct_queue::TlbTarget::Engines,&mut io,&mut send,&mut recv,&mut out),Err(ct_queue::Error::Event{..})));
        assert_eq!(io.ram[ct_setup::G2H_DESCRIPTOR/4],0);
        assert_eq!(q.invalidate_tlb(ct_queue::TlbTarget::Engines,&mut io,&mut send,&mut recv,&mut out),Err(ct_queue::Error::Poisoned));
        assert_eq!(io.notifications,1);
    }
    let mut io=schedule_model(&[1,0x90008003]);io.tick=500_000_000;
    let mut q=ct_queue::Queue::registered();let mut send=vec![0;1024];let mut recv=vec![0;4096];let mut out=[0;256];
    assert_eq!(q.invalidate_tlb(ct_queue::TlbTarget::Engines,&mut io,&mut send,&mut recv,&mut out),Err(ct_queue::Error::Timeout));
    assert!(q.log_pending());
    assert_eq!(q.invalidate_tlb(ct_queue::TlbTarget::Engines,&mut io,&mut send,&mut recv,&mut out),Err(ct_queue::Error::Poisoned));
    assert_eq!(io.notifications,1);
}
#[test]
fn ctb_schedule_rejects_wrong_event_and_never_replays(){
    for words in [vec![3,0x90001002,2,0],vec![3,0x90001003,1,0],
        vec![2,0x90001002,1],vec![4,0x90001002,1,0,0],vec![0x10001,0xf0000000],
        vec![0x10001,0xe0000061],vec![0x10001,0xd0000001]] {
        let mut io=schedule_model(&words);let mut q=ct_queue::Queue::registered();
        assert!(matches!(schedule_exchange(&mut q,&mut io),Err(ct_queue::Error::Event{..})));
        assert_eq!(io.ram[ct_setup::G2H_DESCRIPTOR/4],0);
        assert_eq!(schedule_exchange(&mut q,&mut io),Err(ct_queue::Error::Poisoned));
        assert_eq!(io.notifications,1);
    }
}
#[test]
fn rcs_postsync_targets_ppgtt_with_ordered_qword_and_aligned_tail(){
    let words=lrc::completion_commands(0x123456780,0x51c0ffee).unwrap();
    assert_eq!(words,[0x7a000004,0x104000,0x23456780,1,0x51c0ffee,0,0x01000000,0x02800000]);
    assert_eq!(words[1]&(1<<24),0); // PPGTT, not GGTT
    assert_eq!(words.len()*4%8,0);
    for address in [0,1,0x100004,1<<48,u64::MAX] {
        assert_eq!(lrc::completion_commands(address,1),Err(lrc::Error::Address));
    }
}

#[test]
fn ctb_log_notification_is_retained_and_not_scheduling_completion(){
    let mut io=schedule_model(&[1,0x90008003,3,0x90001002,1,0]);
    let mut q=ct_queue::Queue::registered();
    let reply=schedule_exchange(&mut q,&mut io).unwrap();
    assert_eq!(reply.next_head,6);assert!(q.log_pending());
    assert_eq!(io.notifications,1); // no premature flush-complete
    let mut io=schedule_model(&[1,0x90008003]);io.tick=500_000_000;
    let mut q=ct_queue::Queue::registered();
    assert_eq!(schedule_exchange(&mut q,&mut io),Err(ct_queue::Error::Timeout));
    assert!(q.log_pending());
    assert_eq!(schedule_exchange(&mut q,&mut io),Err(ct_queue::Error::Poisoned));
}
#[test]
fn ctb_log_notification_can_precede_a_fenced_response(){
    let mut io=schedule_model(&[1,0x90008003,0x10001,0xf0000000]);
    let mut q=ct_queue::Queue::registered();
    assert_eq!(ct_exchange(&mut q,&mut io).unwrap().kind,ReplyKind::Success);
    assert!(q.log_pending());assert_eq!(io.ram[ct_setup::G2H_DESCRIPTOR/4],4);
}

#[test]
fn rcs_start_orders_hwsp_mode_and_posting_read_and_stops_on_fault(){
    struct EngineBus{ops:Vec<(bool,u32,u32)>,fail:usize}
    impl upload::Bus for EngineBus{
        type Fault=();
        fn read(&mut self,r:u32)->Result<u32,()>{
            if self.ops.len()==self.fail{return Err(());}self.ops.push((false,r,0));Ok(0)
        }
        fn write(&mut self,r:u32,v:u32)->Result<(),()>{
            if self.ops.len()==self.fail{return Err(());}self.ops.push((true,r,v));Ok(())
        }
        fn publish(&mut self){} fn now_ns(&mut self)->u64{0} fn relax(&mut self){}
    }
    let expected=vec![(true,0x2098,u32::MAX),(true,0x2080,0x07300000),
        (true,0x229c,0x80008),(true,0x209c,0x1000000),(false,0x209c,0),(true,0x14800,0x10001)];
    let mut bus=EngineBus{ops:vec![],fail:usize::MAX};
    assert_eq!(gt::start_rcs(&mut bus,0x07300000),Ok(()));assert_eq!(bus.ops,expected);
    for fail in 0..expected.len(){
        let mut bus=EngineBus{ops:vec![],fail};
        assert_eq!(gt::start_rcs(&mut bus,0x07300000),Err(gt::Error::Io(())));
        assert_eq!(bus.ops,expected[..fail]);
    }
    for hwsp in [0,1,0x07300001,1<<32,u64::MAX]{
        let mut bus=EngineBus{ops:vec![],fail:usize::MAX};
        assert_eq!(gt::start_rcs(&mut bus,hwsp),Err(gt::Error::Address));assert!(bus.ops.is_empty());
    }
}

#[path = "../../../kernel/src/intel/intel_irq.rs"]
mod intel_irq;
struct IrqBus{reads:std::collections::VecDeque<(u32,u32)>,writes:Vec<(u32,u32)>,clock:u64,tick:u64,fail:Option<usize>}
impl upload::Bus for IrqBus{
    type Fault=();
    fn read(&mut self,r:u32)->Result<u32,()>{
        let (reg,value)=self.reads.pop_front().expect("unexpected IRQ read");assert_eq!(r,reg);Ok(value)
    }
    fn write(&mut self,r:u32,v:u32)->Result<(),()>{
        let fail=self.fail==Some(self.writes.len());self.writes.push((r,v));if fail{Err(())}else{Ok(())}
    }
    fn publish(&mut self){} fn now_ns(&mut self)->u64{let now=self.clock;self.clock=self.clock.wrapping_add(self.tick);now} fn relax(&mut self){}
}
fn irq_bus(reads:&[(u32,u32)])->IrqBus{IrqBus{reads:reads.iter().copied().collect(),writes:vec![],clock:0,tick:1,fail:None}}
#[test]
fn vcs0_initializes_status_page_with_vdbox_awake() {
    let mut bus = irq_bus(&[(0xd50,0),(0xd50,1),(0x1c3f1c,0x40),(0xcf34,0x80),(0x8718,1),(0x1c009c,0),(0xd50,0)]);
    gt::start_vcs0(&mut bus, 0xe040000).unwrap();
    assert!(bus.reads.is_empty());
    assert_eq!(bus.writes, [(0xc71c,0x800000ff),(0xa540,0x10000),(0xa540,0x10001),
        (0x1c3f1c,0x48),(0xcf34,0x88),(0x8718,0x800001),
        (0x1c0098,u32::MAX),(0x1c0080,0xe040000),(0x1c029c,0x80008),
        (0x1c009c,0x1000000),(0xa540,0x10000)]);
}

#[test]
fn rcs_workarounds_apply_gt_and_mcr_unicast_rmw() {
    let mut bus = irq_bus(&[
        (0x26c0, 0x1000),
        (0xfd0, 1),
        (0x6604, 0x00ff_0010),
        (0x8718, 0x10),
        (0x8724, 0x0),
        (0xb158, 0x1234_0200),
        (0xb188, 0x0),
        (0xe530, 0x0000_0025),
    ]);
    gt::apply_rcs_workarounds(&mut bus).unwrap();
    assert!(bus.reads.is_empty());
    assert_eq!(bus.writes, [
        (0x209c, 0x1000_0000),
        (0x20c4, 0x3fff_0912),
        (0x26c0, 0x13ff),
        (0xfd4, 1 << 31),
        (0x7004, 0x0800_0800),
        (0x7044, 0x0020_0020),
        (0x6208, 0x0020_0020),
        (0x7304, 0x2000_2000),
        (0xe18c, 0x0021_0021),
        (0xe49c, 0x0200_0200),
        (0xe4f4, 0x0002_0002),
        (0xfd4, 0), (0xfd4, 1 << 31), (0x6604, 0x0004_0010),
        (0xfd4, 0), (0xfd4, 1 << 31), (0x8718, 0x0080_0010),
        (0xfd4, 0), (0xfd4, 1 << 31), (0x8724, 0x4000_0000),
        (0xfd4, 0), (0xfd4, 1 << 31), (0xb158, 0x1234_01ff),
        (0xfd4, 0), (0xfd4, 1 << 31), (0xb188, 0x0000_0008),
        (0xfd4, 0), (0xfd4, 1 << 31), (0xe530, 0x0000_0045),
        (0xfd0, 1),
    ]);
}

#[test]
fn intel_rcs_irq_arms_only_render_user_and_rejects_stale_state(){
    use intel_irq::*;
    let mut io=irq_bus(&[(TILE,0),(TILE,0),(MASTER,0),(BANK,0),(TILE,1<<31)]);
    assert_eq!(arm(&mut io),Ok(()));
    assert_eq!(io.writes,[(TILE,0),(0x190030,0),(0x190090,u32::MAX),
        (0x190030,1<<16),(0x190090,!(1<<16)),(TILE,1<<31)]);
    for (tile,master,bank) in [(1,0,0),(0,2,0),(0,0,1)]{
        let mut io=irq_bus(&[(TILE,0),(TILE,tile),(MASTER,master),(BANK,bank)]);
        assert_eq!(arm(&mut io),Err(Error::Pending{tile,master,bank}));assert_eq!(io.writes.len(),3);
    }
}
#[test]
fn intel_rcs_irq_acknowledges_shared_identity_before_bank(){
    use intel_irq::*;
    let mut io=irq_bus(&[(TILE,1),(MASTER,1),(BANK,1),(IDENTITY,0),(IDENTITY,0x80000001),(TILE,1<<31)]);
    assert_eq!(acknowledge(&mut io),Ok(0x80000001));
    assert_eq!(io.writes,[(TILE,0),(TILE,1),(SELECTOR,1),(MASTER,1),(IDENTITY,1<<31),(BANK,1),(TILE,1<<31)]);
    for identity in [0x80010001,0x80100001,0x80000002,0xffffffff]{
        let mut io=irq_bus(&[(TILE,1),(MASTER,1),(BANK,1),(IDENTITY,identity)]);
        assert_eq!(acknowledge(&mut io),Err(Error::Identity(identity)));
        assert!(!io.writes.iter().any(|(r,_)|*r==BANK));
    }
}
#[test]
fn intel_rcs_irq_preserves_unowned_summary_bits() {
    use intel_irq::*;
    for (tile,master,bank,expected_bank) in [(3,1,1,0),(1,3,1,0),(1,1,3,3),(1,0,0,0)] {
        let mut io=irq_bus(&[(TILE,tile),(MASTER,master),(BANK,bank)]);
        assert_eq!(acknowledge(&mut io),Err(Error::Pending{tile,master,bank:expected_bank}));
        assert!(!io.writes.iter().any(|(r,_)|matches!(*r,MASTER|BANK|IDENTITY)));
        assert!(!io.writes.contains(&(TILE,1<<31)));
    }
}
#[test]
fn intel_rcs_irq_identity_wait_is_bounded_and_cleanup_attempts_all_masks(){
    use intel_irq::*;
    for tick in [10_000_000,u64::MAX]{
        let mut io=irq_bus(&[(TILE,1),(MASTER,1),(BANK,1),(IDENTITY,0)]);io.tick=tick;
        assert_eq!(acknowledge(&mut io),Err(Error::Timeout));
    }
    let mut io=irq_bus(&[(TILE,1),(MASTER,1),(BANK,1),(IDENTITY,0)]);io.clock=u64::MAX;io.tick=1;
    assert_eq!(acknowledge(&mut io),Err(Error::Clock));
    for fail in 0..3{
        let mut io=irq_bus(&[(TILE,0)]);io.fail=Some(fail);
        assert_eq!(mask(&mut io),Err(Error::Io(())));assert_eq!(io.writes.len(),3);
    }
}

#[test]
fn ctb_disable_and_deregister_require_separate_context_events(){
    let mut io=schedule_model(&[3,0x90001002,1,0,2,0x90004600,1]);
    let mut q=ct_queue::Queue::registered();let mut send=vec![0;1024];let mut recv=vec![0;4096];let mut out=[0;256];
    assert_eq!(q.disable(&mut io,1,&mut send,&mut recv,&mut out).unwrap().next_head,4);
    assert_eq!(q.deregister(&mut io,1,&mut send,&mut recv,&mut out).unwrap().next_head,7);
    assert_eq!(&io.ram[ct_setup::H2G_RING/4..ct_setup::H2G_RING/4+7],
        &[0x10003,0x20001001,1,0,0x20002,0x20004503,1]);
    for words in [vec![3,0x90001002,1,0],vec![2,0x90004600,2],vec![1,0x90004600]]{
        let mut io=schedule_model(&words);let mut q=ct_queue::Queue::registered();
        assert!(matches!(q.deregister(&mut io,1,&mut send,&mut recv,&mut out),Err(ct_queue::Error::Event{..})));
        assert_eq!(q.deregister(&mut io,1,&mut send,&mut recv,&mut out),Err(ct_queue::Error::Poisoned));
        assert_eq!(io.notifications,1);
    }
}

#[test]
fn ctb_enabled_context_kick_is_fast_without_fake_completion(){
    let mut io=CtModel::new(None);let mut q=ct_queue::Queue::registered();let mut send=vec![0;1024];
    for fence in 1..=1500{
        let start=io.ram[1] as usize;
        assert_eq!(q.submit(&mut io,1,&mut send),Ok(()));
        let words=(0..3).map(|i|io.ram[ct_setup::H2G_RING/4+(start+i)%1024]).collect::<Vec<_>>();
        assert_eq!(words,[fence<<16|2,0x20001000,1]);
        assert_eq!(io.ram[ct_setup::G2H_DESCRIPTOR/4],0);
    }
    io.reply=Some((1501,0xf0000000));
    assert_eq!(ct_exchange(&mut q,&mut io).unwrap().fence,1501);
}
#[test]
fn ctb_slpc_minimum_is_published_in_order_without_waiting_for_a_reply(){
    let mut io=CtModel::new(None);let mut q=ct_queue::Queue::registered();
    let mut send=vec![0;1024];
    io.ram[0]=1; // GuC head leaves no free slot.
    assert_eq!(q.try_set_min_frequency(&mut io,2250,&mut send),Ok(false));
    assert!(io.writes.is_empty());
    io.ram[0]=0;
    for (index,mhz) in [2250,800].into_iter().enumerate(){
        assert_eq!(q.try_set_min_frequency(&mut io,mhz,&mut send),Ok(true));
        let at=ct_setup::H2G_RING/4+index*5;
        assert_eq!(&io.ram[at..at+5],&[(((index+1) as u32)<<16)|4,0x20003003,0x602,6,mhz]);
    }
    assert_eq!(io.notifications,2);
    io.reply=Some((3,0xf0000000));
    assert_eq!(ct_exchange(&mut q,&mut io).unwrap().fence,3);
}
#[test]
fn ctb_wire_fence_wrap_preserves_full_tlb_sequence(){
    let mut io=CtModel::new(None);let mut q=ct_queue::Queue::registered();
    let mut send=vec![0;1024];let mut recv=vec![0;4096];let mut out=[0;256];
    for _ in 0..u16::MAX {
        q.submit(&mut io,1,&mut send).unwrap();
        io.writes.clear();
    }
    io.reply=Some((0,0xf0000000));
    assert_eq!(ct_exchange(&mut q,&mut io).unwrap().fence,0);
    io.reply=None;
    let start=io.ram[1] as usize;
    let event=ct_setup::G2H_RING/4+2;
    io.ram[event..event+3].copy_from_slice(&[2,0x90007001,65537]);
    io.ram[(ct_setup::G2H_DESCRIPTOR+4)/4]=5;
    let (sequence,_)=q.invalidate_tlb(ct_queue::TlbTarget::Engines,&mut io,&mut send,&mut recv,&mut out).unwrap();
    assert_eq!(sequence,65537);
    assert_eq!(io.ram[ct_setup::H2G_RING/4+(start+2)%1024],sequence);
}
#[test]
fn ctb_partial_kick_publication_poison_prevents_replay(){
    for offset in [ct_setup::H2G_RING,ct_setup::H2G_RING+4,ct_setup::H2G_RING+8,4]{
        let mut io=CtModel::new(None);io.fail_write=Some(offset);
        let mut q=ct_queue::Queue::registered();let mut send=vec![0;1024];
        assert_eq!(q.submit(&mut io,1,&mut send),Err(ct_queue::Error::Io(())));
        let writes=io.writes.len();io.fail_write=None;
        assert_eq!(q.submit(&mut io,1,&mut send),Err(ct_queue::Error::Poisoned));
        assert_eq!(io.writes.len(),writes);
    }
}

#[test]
fn rcs_batch_dispatch_uses_ppgtt_and_retained_predicate_workaround(){
    let words=lrc::batch_commands(0x101000,0x07400000,0x51c0ffee).unwrap();
    for address in [0x07400000,0x07400040] {
        let packet=lrc::batch_commands(0x101000,address,0x1234567851c0ffee).unwrap();
        assert_eq!(&packet[..6],&[0x10600003,0x07400080,0,0x51c0ffee,0x12345678,0]);
    }
    assert_eq!(&words[6..18],&[0x04000001,0x14c80002,0x3b8,0x0700eff8,0,
        0x18800101,0x101000,0,0x18800001,0x0700e800,0,0x04000000]);
    assert_eq!(&words[18..24],&[0x7a000004,1,0,0,0,0]);
    assert_eq!(&words[24..30],&[0x7a000204,0x101010a1,0,0,0,0]);
    assert_eq!(&words[30..],&[0x7a000004,0x1104080,0x07400000,0,0x51c0ffee,0,0x01000000,0x04000001,0x02800000,0]);
    assert_eq!(words.len()*4%8,0);
    assert_eq!(lrc::store_batch(0x100008,0xba7c0001).unwrap(),
        [0x10000002,0x100008,0,0xba7c0001,0x05000000]);
    for address in [0,1,0x100004,1<<48,u64::MAX]{
        assert_eq!(lrc::batch_commands(address,0x100000,1),Err(lrc::Error::Address));
    }
    for address in [0,1,0x100002,1<<48,u64::MAX]{
        assert_eq!(lrc::store_batch(address,1),Err(lrc::Error::Address));
    }
}

#[derive(Default)]
struct TableUpdateIo {
    calls:Vec<&'static str>,
    fail:Option<&'static str>,
    live:Vec<u8>,
}
impl TableUpdateIo {
    fn step(&mut self,name:&'static str)->Result<(),u8>{
        self.calls.push(name);
        if self.fail==Some(name){Err(7)}else{Ok(())}
    }
}
impl ppgtt::UpdateIo for TableUpdateIo {
    type Error=u8;
    type Disabled=u32;
    type Invalidated=u32;
    fn disable(&mut self)->Result<u32,u8>{self.step("disable")?;Ok(11)}
    fn publish(&mut self,tables:&[u8])->Result<(),u8>{
        // A failed publication may already have modified live memory.
        self.live=tables.to_vec();self.step("publish")
    }
    fn invalidate(&mut self)->Result<u32,u8>{self.step("invalidate")?;Ok(13)}
}
#[test]
fn ppgtt_updates_validate_before_hardware_and_allow_corrected_retry(){
    let mut state=ppgtt::Updates::default();let mut io=TableUpdateIo::default();
    let mut staging=vec![0;8*4096];
    let mut mapping=ppgtt::Mapping{gpu:1,dma:0x20000,bytes:4096,writable:true,pat:3};
    assert_eq!(state.replace(&mut io,&mut staging,0x10000,&[mapping],None),
        Err(ppgtt::UpdateError::Build(ppgtt::Error::Address)));
    assert!(io.calls.is_empty());assert!(io.live.is_empty());
    mapping.gpu=0x100000;
    assert_eq!(state.replace(&mut io,&mut staging[..4096],0x10000,&[mapping],None),
        Err(ppgtt::UpdateError::Build(ppgtt::Error::Capacity)));
    assert!(io.calls.is_empty());
    assert_eq!(state.replace(&mut io,&mut staging,0x10000,&[mapping],None),Ok((11,13)));
    assert_eq!(io.calls,["disable","publish","invalidate"]);
    assert_eq!(io.live,staging[..4*4096]);
}
#[test]
fn ppgtt_replacement_reuses_dirty_pages_without_touching_unpublished_capacity() {
    let mut state = ppgtt::Updates::default();
    let mut io = TableUpdateIo::default();
    let mut staging = vec![0xaa; 8 * 4096];
    let mut map = ppgtt::Mapping { gpu: 4096, dma: 0x20000, bytes: 4096, writable: true, pat: 0 };
    for address in [4096, 8192] {
        map.gpu = address;
        state.replace(&mut io, &mut staging, 0x10000, &[map], None).unwrap();
        assert_eq!(io.live.len(), 4 * 4096);
        assert_eq!(walk_ppgtt(&io.live, 0x10000, address), Some(0x20003));
        assert_eq!(walk_ppgtt(&io.live, 0x10000, 12288 - address), None);
        assert!(staging[io.live.len()..].iter().all(|&byte| byte == 0xaa));
    }
}
#[test]
fn ppgtt_update_failure_at_each_hardware_stage_is_terminal(){
    for (index,stage) in ["disable","publish","invalidate"].into_iter().enumerate(){
        let mut state=ppgtt::Updates::default();
        let mut io=TableUpdateIo{fail:Some(stage),..Default::default()};
        let mut staging=vec![0;4*4096];
        let mapping=ppgtt::Mapping{gpu:0x100000,dma:0x20000,bytes:4096,writable:true,pat:3};
        assert_eq!(state.replace(&mut io,&mut staging,0x10000,&[mapping],None),Err(ppgtt::UpdateError::Io(7)));
        assert_eq!(io.calls,["disable","publish","invalidate"][..=index]);
        let retained=io.live.clone();let scratch=staging.clone();
        io.fail=None;
        assert_eq!(state.replace(&mut io,&mut staging,0x10000,&[mapping],None),Err(ppgtt::UpdateError::Lost));
        assert_eq!(io.calls.len(),index+1);assert_eq!(io.live,retained);assert_eq!(staging,scratch);
    }
}
#[test]
fn ppgtt_updates_restore_zero_mapping_after_unbind(){
    let mut state=ppgtt::Updates::default();let mut io=TableUpdateIo::default();
    let mut staging=vec![0;4*4096];let root=0x10000;
    let zero=ppgtt::ZeroRange{gpu:0x100000,bytes:8192,page_dma:0x30000};
    let mapping=ppgtt::Mapping{gpu:0x100000,dma:0x20000,bytes:4096,writable:true,pat:3};
    state.replace(&mut io,&mut staging,root,&[mapping],Some(zero)).unwrap();
    let walk=|tables:&[u8],gpu:u64|{
        let mut table=0;
        for shift in [39,30,21,12] {
            let at=table+((gpu>>shift)&511) as usize*8;
            let entry=u64::from_le_bytes(tables[at..at+8].try_into().unwrap());
            if shift==12{return entry;}
            assert_eq!(entry&3,3);table=((entry&!4095)-root) as usize;
        }
        unreachable!()
    };
    assert_eq!(walk(&io.live,0x100000),0x2001b);
    assert_eq!(walk(&io.live,0x101000),0x30019);
    state.replace(&mut io,&mut staging,root,&[],Some(zero)).unwrap();
    assert_eq!(walk(&io.live,0x100000),0x30019);
    assert_eq!(walk(&io.live,0x101000),0x30019);
    assert_eq!(io.calls,["disable","publish","invalidate","disable","publish","invalidate"]);
}

use lrc as intel_lrc;
#[path = "../../../kernel/src/intel/intel_rcs.rs"]
mod rcs;
struct RcsModel {
    ring:[u32;1024],previous:Option<core::ops::Range<usize>>,
    expected:u64,fence:u64,fence_override:Option<u64>,count:u64,identity:u32,time:u64,
    step:u64,fail:Option<&'static str>,calls:Vec<&'static str>,
    irq_on_wait:bool,complete:bool,extra_irq:u64,wraps:usize,last_tail:u32,
}
impl Default for RcsModel {
    fn default()->Self{Self{ring:[0;1024],previous:None,expected:0,fence:0,fence_override:None,count:0,
        identity:0x80000001,time:0,step:1,fail:None,calls:vec![],irq_on_wait:false,complete:true,
        extra_irq:0,wraps:0,last_tail:0}}
}
impl RcsModel {
    fn step_call(&mut self,name:&'static str)->Result<(),u8>{
        self.calls.push(name);if self.fail==Some(name){Err(7)}else{Ok(())}
    }
}
impl rcs::Io for RcsModel {
    type Error=u8;type Scheduled=u32;
    fn publish(&mut self,p:&rcs::Packet)->Result<(),u8>{
        self.step_call("publish")?;
        let current=p.start..p.start+p.words.len()*4;
        for r in [p.padding.clone(),current.clone()]{
            assert!(r.start<=r.end && r.end<=4096);
            if !r.is_empty(){
                if let Some(old)=&self.previous{assert!(r.end<=old.start || r.start>=old.end);}
            }
        }
        for at in p.padding.clone().step_by(4){self.ring[at/4]=0;}
        self.ring[p.start/4..current.end/4].copy_from_slice(&p.words);
        self.expected=u64::from(p.words[34])|(u64::from(p.words[35])<<32);
        if p.tail<self.last_tail{self.wraps+=1;}
        self.last_tail=p.tail;self.previous=Some(current);Ok(())
    }
    fn kick(&mut self)->Result<u32,u8>{
        self.step_call("kick")?;
        if self.complete{self.fence=self.fence_override.unwrap_or(self.expected);self.count+=1+self.extra_irq;}
        Ok(self.last_tail)
    }
    fn fence(&mut self)->Result<u64,u8>{self.step_call("fence")?;Ok(self.fence)}
    fn irq_count(&mut self)->Result<u64,Self::Error>{Ok(self.count)}
    fn acknowledge(&mut self)->Result<u32,u8>{self.step_call("ack")?;Ok(self.identity)}
    fn now_ns(&mut self)->u64{let now=self.time;self.time=self.time.wrapping_add(self.step);now}
    fn wait_irq(&mut self,baseline:u64,deadline:u64){
        if self.irq_on_wait {
            assert_eq!(self.count,baseline);
            assert!(deadline>self.time);
            self.calls.push("wait_irq");
            self.fence=self.expected;
            self.count+=1;
        }
    }
    fn relax(&mut self){}
}
#[test]
fn rcs_queue_rechecks_hardware_after_interrupt_wake(){
    let mut q=rcs::Queue::default();
    let mut io=RcsModel{complete:false,irq_on_wait:true,count:7,..Default::default()};
    q.execute(&mut io,0x101000,0x7400000,33).unwrap();
    assert_eq!(io.calls,["publish","kick","fence","wait_irq","fence","ack"]);
}
#[test]
fn rcs_submission_returns_before_completion_and_retirement_owns_the_ring_slot(){
    let mut q=rcs::Queue::default();
    let mut io=RcsModel{complete:false,irq_on_wait:true,..Default::default()};
    q.submit(&mut io,0x101000,0x7400000,1).unwrap();
    assert_eq!(io.calls,["publish","kick"]);
    assert_eq!(q.last_sequence(),None);
    assert_eq!(q.submit(&mut io,0x102000,0x7400000,2),Err(rcs::Error::Protocol(rcs::Failure::Pending)));
    assert_eq!(q.pending_sequence(),Some(1));
    let receipt=q.retire(&mut io).unwrap();
    assert_eq!(receipt.sequence,1);
    assert_eq!(receipt.scheduled,receipt.tail);
    assert_eq!(q.pending_sequence(),None);
    assert_eq!(q.last_sequence(),Some(1));
    assert_eq!(q.retire(&mut io).unwrap_err(),rcs::Error::Protocol(rcs::Failure::Idle));
    assert_eq!(io.calls,["publish","kick","fence","wait_irq","fence","ack"]);
}
#[test]
fn rcs_prefix_reserves_its_slot_until_the_group_retires() {
    let mut q=rcs::Queue::default();
    let mut io=RcsModel{complete:false,..Default::default()};
    q.submit_prefix(&mut io,0x101000,0x7400040,1).unwrap();
    assert_eq!(q.last_sequence(),None);
    assert_eq!(q.submit_prefix(&mut io,0x102000,0x7400080,2),Err(rcs::Error::Protocol(rcs::Failure::Pending)));
    assert_eq!(q.submit(&mut io,0x102000,0x7400040,2),Err(rcs::Error::Protocol(rcs::Failure::Sequence)));
    assert_eq!(q.submit(&mut io,0x102000,0x7400000,1),Err(rcs::Error::Protocol(rcs::Failure::Sequence)));
    assert_eq!(io.calls,["publish","kick"]);
    assert_eq!(io.ring[36],0);
    io.complete=true;
    q.execute(&mut io,0x102000,0x7400000,2).unwrap();
    assert_eq!(q.last_sequence(),Some(2));
    assert_eq!(io.calls,["publish","kick","publish","kick","fence","ack"]);
}
#[test]
fn following_prefix_survives_previous_terminal_retirement() {
    let mut q=rcs::Queue::default();
    let mut io=RcsModel{complete:false,count:7,..Default::default()};
    q.submit(&mut io,0x101000,0x7400000,1).unwrap();
    assert!(q.submit_prefix(&mut io,0x102000,0x7400000,2).is_err());
    q.submit_prefix(&mut io,0x102000,0x7400040,2).unwrap();
    assert_eq!(q.seal_prefix(&mut io,0x7400000),Err(rcs::Error::Protocol(rcs::Failure::Pending)));
    io.count=8;io.fence=1;
    assert_eq!(q.retire(&mut io).unwrap().sequence,1);
    assert_eq!(q.prefix_sequence(),Some(2));
    q.seal_prefix(&mut io,0x7400000).unwrap();
    io.fence=2;
    assert!(q.poll(&mut io).unwrap().is_none());
    io.count=9;
    assert_eq!(q.retire(&mut io).unwrap().sequence,2);
}
#[test]
fn lone_prefix_can_retire_without_another_user_batch() {
    let mut q=rcs::Queue::default();
    let mut io=RcsModel{complete:false,..Default::default()};
    q.submit_prefix(&mut io,0x101000,0x7400040,1).unwrap();
    io.complete=true;
    q.seal_prefix(&mut io,0x7400000).unwrap();
    assert_eq!(q.retire(&mut io).unwrap().sequence,1);
    assert_eq!(io.ring[24],0x7a000204); // batch cache flush
    assert_eq!(io.ring[40..70],[0;30]); // no second flush before terminal receipt
    assert_eq!(io.ring[76],0x02<<23); // terminal interrupt
    assert_eq!(io.calls,["publish","kick","publish","kick","fence","ack"]);
}
#[test]
fn rcs_poll_keeps_the_packet_until_both_fence_and_irq_arrive(){
    for irq_first in [false,true] {
        let mut q=rcs::Queue::default();
        let mut io=RcsModel{complete:false,..Default::default()};
        q.submit(&mut io,0x101000,0x7400000,7).unwrap();
        if irq_first {io.count=1;} else {io.fence=7;}
        assert!(q.poll(&mut io).unwrap().is_none());
        assert_eq!(io.calls,["publish","kick","fence"]);
        assert_eq!(q.last_sequence(),None);
        io.count=1;io.fence=7;
        assert_eq!(q.poll(&mut io).unwrap().unwrap().sequence,7);
        assert_eq!(io.calls,["publish","kick","fence","fence","ack"]);
    }
}
#[test]
fn rcs_queue_wraps_without_overwriting_previous_packet_and_preserves_64bit_fences(){
    let mut q=rcs::Queue::default();let mut io=RcsModel::default();
    for i in 1..=1000 {
        let sequence=(1<<32)+i;
        let receipt=q.execute(&mut io,0x101080,0x7400000,sequence).unwrap();
        assert_eq!(receipt.sequence,sequence);assert_eq!(receipt.identity,0x80000001);
        assert_eq!(receipt.tail,io.last_tail);assert_eq!(receipt.tail%8,0);
    }
    assert_eq!(io.wraps,39);assert_eq!(io.count,1000);
}
#[test]
fn rcs_queue_rejects_invalid_roots_and_reused_sequence_before_side_effects(){
    let mut q=rcs::Queue::default();let mut io=RcsModel::default();
    assert_eq!(q.execute(&mut io,0,0x7400000,1).unwrap_err(),
        rcs::Error::Protocol(rcs::Failure::Command(lrc::Error::Address)));
    assert!(io.calls.is_empty());
    assert_eq!(q.execute(&mut io,0x101000,0x7400000,0).unwrap_err(),rcs::Error::Protocol(rcs::Failure::Sequence));
    q.execute(&mut io,0x101000,0x7400000,9).unwrap();let calls=io.calls.len();
    for sequence in [0,8,9]{
        assert_eq!(q.execute(&mut io,0x101000,0x7400000,sequence).unwrap_err(),rcs::Error::Protocol(rcs::Failure::Sequence));
        assert_eq!(io.calls.len(),calls);
    }
    q.execute(&mut io,0x101000,0x7400000,u64::MAX).unwrap();
    assert_eq!(io.expected,u64::MAX);
    assert_eq!(q.execute(&mut io,0x101000,0x7400000,1).unwrap_err(),rcs::Error::Protocol(rcs::Failure::Sequence));
}
#[test]
fn rcs_queue_never_replays_after_any_hardware_io_failure(){
    for failure in ["publish","kick","fence","ack"] {
        let mut q=rcs::Queue::default();let mut io=RcsModel{fail:Some(failure),..Default::default()};
        assert_eq!(q.execute(&mut io,0x101000,0x7400000,1).unwrap_err(),rcs::Error::Io(7));
        let calls=io.calls.len();io.fail=None;
        assert_eq!(q.execute(&mut io,0x101000,0x7400000,2).unwrap_err(),rcs::Error::Protocol(rcs::Failure::Lost));
        assert_eq!(io.calls.len(),calls);
    }
}
#[test]
fn rcs_queue_requires_fresh_full_fence_and_exact_irq_with_bounded_time(){
    for mut io in [
        RcsModel{complete:false,fence:1,count:10,step:5_000_000_000,..Default::default()},
        // Matching low dword and a fresh IRQ must not hide a stale high dword.
        RcsModel{fence_override:Some(1),step:5_000_000_000,..Default::default()},
        // Matching full fence without a fresh interrupt is also insufficient.
        RcsModel{complete:false,fence:(1<<32)+1,step:5_000_000_000,..Default::default()},
        RcsModel{extra_irq:1,..Default::default()},
        RcsModel{identity:0x80000002,..Default::default()},
        RcsModel{complete:false,time:u64::MAX-1,..Default::default()},
    ] {
        let mut q=rcs::Queue::default();
        let failure=q.execute(&mut io,0x101000,0x7400000,(1<<32)+1).unwrap_err();
        assert!(matches!(failure,rcs::Error::Protocol(rcs::Failure::Timeout{..}|rcs::Failure::IrqCount(2)|rcs::Failure::Identity(0x80000002)|rcs::Failure::Clock)));
        let calls=io.calls.len();assert!(calls<10);
        assert_eq!(q.execute(&mut io,0x101000,0x7400000,(1<<32)+2).unwrap_err(),rcs::Error::Protocol(rcs::Failure::Lost));
        assert_eq!(calls,io.calls.len());
    }
    // A heavy 3D frame exceeding 1s must not trip the RCS timeout prematurely.
    let mut slow=RcsModel{complete:false,fence:0,step:2_000_000_000,..Default::default()};
    let mut q=rcs::Queue::default();
    q.submit(&mut slow,0x101000,0x7400000,1).unwrap();
    assert!(q.poll(&mut slow).unwrap().is_none());
}

#[test]
fn intel_timestamp_clock_decodes_sources_and_rejects_unreadable_registers() {
    struct ClockBus { mode:u32,value:u32,fail:bool,reads:Vec<u32> }
    impl upload::Bus for ClockBus {
        type Fault=();
        fn read(&mut self,r:u32)->Result<u32,()> {
            self.reads.push(r);
            if self.fail{return Err(());}
            if r==0xa26c {Ok(self.mode)} else {
                assert_eq!(r,if self.mode&1!=0{0x44074}else{0xd00});Ok(self.value)
            }
        }
        fn write(&mut self,_:u32,_:u32)->Result<(),()>{panic!("clock discovery must not write")}
        fn publish(&mut self){} fn now_ns(&mut self)->u64{0} fn relax(&mut self){}
    }
    for (selector,hz) in [24_000_000,19_200_000,38_400_000,25_000_000].into_iter().enumerate(){
        for shift in 0..4 {
            let mut bus=ClockBus{mode:0,value:(selector as u32)<<3|shift<<1,fail:false,reads:vec![]};
            assert_eq!(gt::timestamp_frequency(&mut bus),Ok(hz>>(3-shift)));
            assert_eq!(bus.reads,vec![0xa26c,0xd00]);
        }
    }
    let mut bus=ClockBus{mode:1,value:18|(4<<12),fail:false,reads:vec![]};
    assert_eq!(gt::timestamp_frequency(&mut bus),Ok(19_200_000));
    for (mode,value) in [(u32::MAX,0),(1,u32::MAX),(0,u32::MAX),(0,4<<3),(0,7<<3)] {
        bus.mode=mode;bus.value=value;
        assert_eq!(gt::timestamp_frequency(&mut bus),Err(gt::Error::Clock));
    }
    bus.fail=true;
    assert_eq!(gt::timestamp_frequency(&mut bus),Err(gt::Error::Io(())));
}

#[test]
fn slpc_reset_overrides_only_the_gtperf_enable_pair() {
    let mut shared = [0xff; 8192];
    boot::initialize_slpc(&mut shared).unwrap();
    let mut expected = [0; 8192];
    expected[..4].copy_from_slice(&8192u32.to_le_bytes());
    expected[192] = 3;
    expected[224] = 1;
    assert_eq!(shared, expected);
    assert_eq!(boot::initialize_slpc(&mut shared[..4096]), Err(boot::Error::Size));
}

#[test]
fn application_scanouts_retire_without_releasing_desktop_slots() {
    let mut slots=ggtt::ScanoutSlots::default();
    let all:Vec<_>=(0..16).map(|_|{
        let slot=slots.available(4096).unwrap();
        slots.published(slot,4096,true);
        slot
    }).collect();
    assert_eq!(slots.available(4096),None);
    for &slot in &all[2..]{slots.published(slot,4096,false);}
    assert_eq!(slots.available(4096),Some(all[2]));
    assert!(!slots.empty());
    for &slot in &all[..2]{slots.published(slot,4096,false);}
    assert!(slots.empty());
}

#[test]
fn native_panel_buffers_coexist_with_replacement_swapchains() {
    let mut slots=ggtt::ScanoutSlots::default();
    let bytes=2880*1920*4;
    let mut bases=Vec::new();
    for _ in 0..8 {
        let base=slots.available(bytes).unwrap();
        assert!(bases.iter().all(|&prev|u64::from(base)>=u64::from(prev)+bytes));
        slots.published(base,bytes,true);
        bases.push(base);
    }
    assert_eq!(slots.available(bytes),None);
    slots.published(bases[2],bytes,false);
    assert_eq!(slots.available(bytes),Some(bases[2]));
    assert_eq!(slots.available(u64::MAX),None);
}

/// Exercise timing independently of the queue's own counters. The test device
/// advances its IRQ and fence separately; only their conjunction retires work.
#[test]
fn rcs_seeded_submission_and_completion_schedules() {
    for seed in 1..=256u64 {
        let mut state = seed;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut io = RcsModel { complete: false, count: next() % 4096, ..Default::default() };
        let mut queue = rcs::Queue::default();
        let mut sequence = 1;
        for _ in 0..64 {
            if next() & 1 != 0 {
                queue.submit_prefix(&mut io, 0x101000, 0x7400040, sequence).unwrap();
                if next() & 1 == 0 {
                    queue.seal_prefix(&mut io, 0x7400000).unwrap();
                } else {
                    sequence += 1;
                    queue.submit(&mut io, 0x102000, 0x7400000, sequence).unwrap();
                }
            } else {
                queue.submit(&mut io, 0x102000, 0x7400000, sequence).unwrap();
            }
            let fence_tick = (next() % 8) as usize;
            let irq_tick = (next() % 8) as usize;
            for tick in 0..=fence_tick.max(irq_tick) {
                if tick == fence_tick { io.fence = sequence; }
                if tick == irq_tick { io.count += 1; }
                let receipt = queue.poll(&mut io).unwrap().map(|r| r.sequence);
                let expected = (tick >= fence_tick && tick >= irq_tick).then_some(sequence);
                assert_eq!(receipt, expected, "seed={seed} submission={sequence} tick={tick}");
            }
            assert_eq!(queue.last_sequence(), Some(sequence), "seed={seed}");
            sequence += 1;
        }
        assert!(io.wraps > 0, "seed={seed} did not cross a ring boundary");
    }
}

#[test]
fn rcs_seeded_device_errors_quarantine_unconfirmed_work() {
    for seed in 0..256u64 {
        let mut queue = rcs::Queue::default();
        let sequence = (1u64 << 32) + seed + 1;
        let mut io = RcsModel { complete: false, count: 4096 + seed, ..Default::default() };
        queue.submit(&mut io, 0x101000, 0x7400000, sequence).unwrap();
        for _ in 0..seed % 11 { assert!(queue.poll(&mut io).unwrap().is_none()); }
        let extra = 1 + seed / 4;
        io.fence = sequence;
        io.count += 1;
        let expected = match seed % 4 {
            0 => {
                io.identity ^= 1 << (extra % 30);
                rcs::Error::Protocol(rcs::Failure::Identity(io.identity))
            }
            1 => {
                io.count += extra;
                rcs::Error::Protocol(rcs::Failure::IrqCount(1 + extra))
            }
            2 => {
                io.fail = Some("fence");
                rcs::Error::Io(7)
            }
            _ => {
                io.fail = Some("ack");
                rcs::Error::Io(7)
            }
        };
        assert_eq!(queue.poll(&mut io).unwrap_err(), expected, "seed={seed}");
        assert_eq!(queue.last_sequence(), None, "seed={seed} falsely retired the batch");
        let calls = io.calls.len();
        assert!(queue.submit(&mut io, 0x102000, 0x7400000, sequence + 1).is_err());
        assert_eq!(io.calls.len(), calls, "seed={seed} published work after losing ownership");
    }
}

#[test]
fn shared_display_irq_reports_only_owned_plane_completions() {
    use intel_irq::*;
    for render in [false, true] {
        let master = (1 << 16) | u32::from(render);
        let mut reads = vec![(TILE,1),(MASTER,master),
            (0x44200,(1 << 31) | (1 << 17)),(0x44418,(1 << 31) | 8)];
        if render { reads.extend([(BANK,1),(IDENTITY,0x80000001)]); }
        reads.push((TILE,1<<31));
        let mut io = irq_bus(&reads);
        assert_eq!(acknowledge_sources(&mut io,2),Ok(Sources{
            render:render.then_some(0x80000001),flipped_pipes:2}));
        assert!(io.reads.is_empty());
        assert!(io.writes.contains(&(0x44418,8)));
        assert!(!io.writes.contains(&(0x44418,(1<<31)|8)));
    }
    let mut io = irq_bus(&[(TILE,1),(MASTER,1<<16),(0x44200,1<<18)]);
    assert!(acknowledge_sources(&mut io,2).is_err());
    assert_eq!(io.writes,[(TILE,0),(TILE,1)]);
}

#[test]
fn display_msi_does_not_advance_render_receipt() {
    use intel_irq::*;
    let mut irq = Interrupts::new(10);
    let mut io = irq_bus(&[(TILE,1),(MASTER,1<<16),(0x44200,1<<16),
        (0x44408,8),(TILE,1<<31),(TILE,1),(MASTER,1),(BANK,1),(IDENTITY,0x80000001),(TILE,1<<31)]);
    assert_eq!(irq.service(&mut io,11,1),Ok(0));
    assert_eq!(irq.take_render(),None);
    assert_eq!(irq.service(&mut io,12,1),Ok(1));
    assert_eq!(irq.service(&mut io,12,1),Ok(1));
    assert_eq!(irq.take_flips(2),0);
    assert_eq!(irq.take_flips(1),1);
    assert_eq!(irq.take_flips(1),0);
    assert_eq!(irq.take_render(),Some(0x80000001));
    assert_eq!(irq.take_render(),None);
    assert_eq!(irq.service(&mut io,14,1),Err(Error::Count));
    // Back-to-back streaming render completions with the same identity coalesce
    // cleanly without raising Error::Count before take_render().
    let mut irq2 = Interrupts::new(10);
    let mut io2 = irq_bus(&[
        (TILE,1),(MASTER,1),(BANK,1),(IDENTITY,0x80000001),(TILE,1<<31),
        (TILE,1),(MASTER,1),(BANK,1),(IDENTITY,0x80000001),(TILE,1<<31),
    ]);
    assert_eq!(irq2.service(&mut io2, 11, 1), Ok(1));
    assert_eq!(irq2.service(&mut io2, 12, 1), Ok(2));
    assert_eq!(irq2.take_render(), Some(0x80000001));
    assert_eq!(irq2.take_render(), None);
    assert!(io2.reads.is_empty());
    assert_eq!(irq.observed_msi(),12);
    assert!(io.reads.is_empty());
}

#[test]
fn render_arriving_during_display_ack_is_not_lost() {
    use intel_irq::*;
    let mut irq = Interrupts::new(10);
    // Display arrived first (MASTER=1<<16); we must NOT read BANK (which
    // locks DW(0) in hardware) when render is unset. RCS arrives right after
    // TILE=1 was cleared and delivers MSI 12 for RCS.
    let mut io = irq_bus(&[
        (TILE,1),(MASTER,1<<16),(0x44200,1<<16),(0x44408,8),(TILE,1<<31),
        (TILE,1),(MASTER,1),(BANK,1),(IDENTITY,0x80000001),(TILE,1<<31),
    ]);
    assert_eq!(irq.service(&mut io,11,1),Ok(0));
    assert_eq!(irq.take_flips(1),1);
    assert_eq!(irq.take_render(),None);
    assert_eq!(irq.service(&mut io,12,1),Ok(1));
    assert_eq!(irq.take_render(),Some(0x80000001));
    assert!(io.reads.is_empty());
    // A subsequent empty re-latched TILE edge is harmlessly re-armed without
    // touching BANK or clearing TILE again after reading MASTER=0.
    let mut empty = irq_bus(&[(TILE,1),(MASTER,0),(TILE,1<<31)]);
    assert_eq!(irq.service(&mut empty,13,1),Ok(1));
    assert_eq!(irq.observed_msi(),13);
    assert_eq!(empty.writes, [(TILE,0),(TILE,1),(TILE,1<<31)]);
    assert!(empty.reads.is_empty());
}

#[test]
fn invalid_render_identity_preserves_simultaneous_display_completion() {
    use intel_irq::*;
    let mut io = irq_bus(&[(TILE,1),(MASTER,0x10001),
        (0x44200,1 << 16),(0x44408,8),(BANK,1),(IDENTITY,0x80000002)]);
    assert_eq!(acknowledge_sources(&mut io,1),Err(Error::Identity(0x80000002)));
    assert_eq!(io.writes,[(TILE,0),(TILE,1),(SELECTOR,1)]);
}

#[test]
fn display_summary_cannot_alias_the_port_interrupt_bank() {
    use intel_irq::*;
    // Even an overbroad ownership mask must never make a port IIR a pipe IIR.
    for bit in 20..24 {
        let mut io = irq_bus(&[(TILE,1),(MASTER,1<<16),(0x44200,1<<bit)]);
        assert!(matches!(acknowledge_sources(&mut io,u8::MAX),Err(Error::Pending{..})));
        assert_eq!(io.writes,[(TILE,0),(TILE,1)]);
    }
}

#[test]
fn restoring_underrun_capture_preserves_live_pipe_interrupt_configuration() {
    let underrun = 1 << 31;
    let plane_done = 1 << 3;
    let mut io = irq_bus(&[(0x44404, plane_done), (0x4440c, 0)]);
    intel_irq::restore_bits(&mut io, 0x44404, underrun, underrun).unwrap();
    intel_irq::restore_bits(&mut io, 0x4440c, underrun, plane_done).unwrap();
    assert_eq!(io.writes, [(0x44404, plane_done | underrun), (0x4440c, 0)]);
}

#[test]
fn primary_plane_interrupt_route_restores_only_its_pipe_bits() {
    use intel_irq::Interrupts;
    let mut irq=Interrupts::new(0);
    let mut io=irq_bus(&[(0x44424,0xffff),(0x4442c,0),(0x44200,0),
        (0x44424,0xfff6),(0x4442c,0x18)]);
    assert!(irq.enable_plane(&mut io,4).is_err());
    irq.enable_plane(&mut io,2).unwrap();
    irq.enable_plane(&mut io,2).unwrap();
    assert_eq!(irq.owned_pipes(),4);
    irq.restore_planes(&mut io).unwrap();
    assert_eq!(irq.owned_pipes(),0);
    assert_eq!(io.writes,[(0x44428,8),(0x4442c,8),(0x44424,0xfff7),(0x44200,1<<31),
        (0x44424,0xfffe),(0x4442c,0x10),(0x44428,8),(0x44200,0)]);
}

#[test]
fn live_tree_incremental_bind_unbind_and_dual_client_root_swap() {
    let mut arena = vec![0u8; 32 * ppgtt::PAGE];
    let dma = 0x1000_0000u64;
    let zero = ppgtt::ZeroRange { gpu: 0x4000_0000, bytes: 0x40_0000, page_dma: 0x2000_0000 };
    let mut client0 = ppgtt::LiveTree::new(1, 16);
    let mut client1 = ppgtt::LiveTree::new(16, 32);
    let mut dirty = Vec::new();

    // Build client0 with one BO, save its root, then build client1 with zero range + BO.
    let m0 = ppgtt::Mapping { gpu: 0x10_0000, dma: 0x3000_0000, bytes: 8192, writable: true, pat: 3 };
    client0.rebuild(&mut arena, dma, &[m0], None, &mut dirty).unwrap();
    assert!(dirty.iter().all(|&p| p == 0 || (1..16).contains(&p)));
    client0.save_root(&arena);

    let m1 = ppgtt::Mapping { gpu: 0x4000_0000, dma: 0x3100_0000, bytes: 4096, writable: true, pat: 3 };
    client1.rebuild(&mut arena, dma, &[m1], Some(zero), &mut dirty).unwrap();
    assert!(dirty.iter().all(|&p| p == 0 || (16..32).contains(&p)));

    // Incremental bind outside zero range touches only new pages and reports touched_zero=false.
    let m2 = ppgtt::Mapping { gpu: 0x20_0000, dma: 0x3200_0000, bytes: 4096, writable: false, pat: 3 };
    let touched_zero = client1.map_incremental(&mut arena, dma, m2, &mut dirty).unwrap();
    assert!(!touched_zero);
    assert!(!dirty.is_empty() && dirty.len() <= 4);

    // Incremental bind inside zero range reports touched_zero=true.
    let m3 = ppgtt::Mapping { gpu: 0x4020_0000, dma: 0x3300_0000, bytes: 4096, writable: true, pat: 3 };
    let touched_zero = client1.map_incremental(&mut arena, dma, m3, &mut dirty).unwrap();
    assert!(touched_zero);

    // Incremental unmap restores zero fallback page inside zero range (collapsing
    // an all-zero private PT back to the shared zero table).
    client1.unmap_incremental(&mut arena, dma, m3.gpu, m3.bytes, &mut dirty).unwrap();
    assert_eq!(dirty.len(), 1);
    let pd_page = dirty[0];
    let pde = u64::from_le_bytes(arena[pd_page * ppgtt::PAGE + (((m3.gpu >> 21) & 511) as usize) * 8..][..8].try_into().unwrap());
    let pt_page = ((pde & !4095) - dma) as usize / ppgtt::PAGE;
    let pte = u64::from_le_bytes(arena[pt_page * ppgtt::PAGE..pt_page * ppgtt::PAGE + 8].try_into().unwrap());
    assert_eq!(pte, zero.page_dma | 0x19);

    // Swapping back to client0 only needs to activate page 0 (4 KiB PML4 root) while keeping client1 intact.
    client1.save_root(&arena);
    assert!(client0.activate_root(&mut arena));
    let pml4_0 = u64::from_le_bytes(arena[0..8].try_into().unwrap());
    let pdp_page = ((pml4_0 & !4095) - dma) as usize / ppgtt::PAGE;
    assert!((1..16).contains(&pdp_page), "client0 root must still point into client0 pool");
    assert!(client1.activate_root(&mut arena));
    let pml4_1 = u64::from_le_bytes(arena[0..8].try_into().unwrap());
    let pdp_page1 = ((pml4_1 & !4095) - dma) as usize / ppgtt::PAGE;
    assert!((16..32).contains(&pdp_page1), "client1 root must still point into client1 pool");
}

#[test]
fn ppgtt_live_tree_scratch_tables_cover_unmapped_holes_and_preserve_zero_range() {
    let mut arena = vec![0u8; 32 * ppgtt::PAGE];
    let dma = 0x1000_0000u64;
    let scratch = ppgtt::ScratchTables {
        page_dma: 0x0500_0000,
        pt_dma: 0x0500_1000,
        pd_dma: 0x0500_2000,
        pdp_dma: 0x0500_3000,
    };
    let zero = ppgtt::ZeroRange { gpu: 0x4000_0000, bytes: 0x40_0000, page_dma: 0x2000_0000 };
    let mut tree = ppgtt::LiveTree::new(1, 32);
    tree.set_scratch(Some(scratch));
    let mut dirty = Vec::new();
    let word = |arena: &[u8], page: usize, slot: usize| -> u64 {
        let off = page * ppgtt::PAGE + slot * 8;
        u64::from_le_bytes(arena[off..off + 8].try_into().unwrap())
    };

    let m0 = ppgtt::Mapping { gpu: 0x10_0000, dma: 0x3000_0000, bytes: 4096, writable: true, pat: 3 };
    tree.rebuild(&mut arena, dma, &[m0], Some(zero), &mut dirty).unwrap();

    // Unmapped PML4 slot points to scratch_pdp (writable + present).
    assert_eq!(word(&arena, 0, 1), scratch.pdp_dma | 3);
    assert_eq!(word(&arena, 0, 511), scratch.pdp_dma | 3);
    // Mapped PML4 slot 0 points into our arena pool; unmapped PDP slot 5 points to scratch_pd.
    let pdp0 = ((word(&arena, 0, 0) & !4095) - dma) as usize / ppgtt::PAGE;
    assert_eq!(word(&arena, pdp0, 5), scratch.pd_dma | 3);
    // Inside mapped PD 0, unmapped PD slot 10 points to scratch_pt.
    let pd0 = ((word(&arena, pdp0, 0) & !4095) - dma) as usize / ppgtt::PAGE;
    assert_eq!(word(&arena, pd0, 10), scratch.pt_dma | 3);
    // Inside mapped PT for 0x10_0000 (slot 0x100), sibling unmapped slot 0x101 points to scratch_page.
    let pt0 = ((word(&arena, pd0, 0) & !4095) - dma) as usize / ppgtt::PAGE;
    assert_eq!(word(&arena, pt0, 0x100), m0.dma | 0x1b);
    assert_eq!(word(&arena, pt0, 0x101), scratch.page_dma | 3);

    // Incremental map in a completely untouched PML4 slot splits off from scratch_pdp.
    let m1 = ppgtt::Mapping { gpu: (3u64 << 39) + 0x2000, dma: 0x3100_0000, bytes: 4096, writable: true, pat: 0 };
    assert!(!tree.map_incremental(&mut arena, dma, m1, &mut dirty).unwrap());
    let pdp3 = ((word(&arena, 0, 3) & !4095) - dma) as usize / ppgtt::PAGE;
    assert_eq!(word(&arena, pdp3, 1), scratch.pd_dma | 3);
    let pd3 = ((word(&arena, pdp3, 0) & !4095) - dma) as usize / ppgtt::PAGE;
    assert_eq!(word(&arena, pd3, 1), scratch.pt_dma | 3);
    let pt3 = ((word(&arena, pd3, 0) & !4095) - dma) as usize / ppgtt::PAGE;
    assert_eq!(word(&arena, pt3, 2), m1.dma | 3);
    assert_eq!(word(&arena, pt3, 3), scratch.page_dma | 3);

    // Unmapping outside zero range restores writable scratch_page PTE; unmapping inside zero range restores read-only zero_page PTE.
    tree.unmap_incremental(&mut arena, dma, m1.gpu, m1.bytes, &mut dirty).unwrap();
    assert_eq!(word(&arena, pt3, 2), scratch.page_dma | 3);

    let m2 = ppgtt::Mapping { gpu: 0x4000_0000, dma: 0x3200_0000, bytes: 4096, writable: true, pat: 3 };
    assert!(tree.map_incremental(&mut arena, dma, m2, &mut dirty).unwrap());
    tree.unmap_incremental(&mut arena, dma, m2.gpu, m2.bytes, &mut dirty).unwrap();
    let pd_z = dirty[0];
    let pde_z = word(&arena, pd_z, ((m2.gpu >> 21) & 511) as usize);
    let pt_z = ((pde_z & !4095) - dma) as usize / ppgtt::PAGE;
    assert_eq!(word(&arena, pt_z, 0), zero.page_dma | 0x19);
}

#[test]
fn rcs_queue_16_deep_stream_pipeline_and_flush_drain() {
    struct StreamIo {
        fence0: u64,
        fence64: u64,
        packets: Vec<[u32; 40]>,
        clock: u64,
        irqs: u64,
    }
    impl rcs::Io for StreamIo {
        type Error = ();
        type Scheduled = ();
        fn publish(&mut self, packet: &rcs::Packet) -> Result<(), ()> {
            self.packets.push(packet.words);
            Ok(())
        }
        fn kick(&mut self) -> Result<(), ()> { Ok(()) }
        fn fence(&mut self) -> Result<u64, ()> { Ok(self.fence0) }
        fn fence_slot(&mut self, offset: usize) -> Result<u64, ()> {
            Ok(if offset == 64 { self.fence64 } else { self.fence0 })
        }
        fn irq_count(&mut self) -> Result<u64, ()> { Ok(self.irqs) }
        fn acknowledge(&mut self) -> Result<u32, ()> { Ok(0x8000_0001) }
        fn try_acknowledge(&mut self) -> Result<Option<u32>, ()> {
            if self.irqs > 0 { self.irqs -= 1; Ok(Some(0x8000_0001)) } else { Ok(None) }
        }
        fn now_ns(&mut self) -> u64 { self.clock += 1000; self.clock }
        fn relax(&mut self) {}
        fn wait_irq(&mut self, _: u64, _: u64) {
            // Simulate GPU finishing the latest published flush or batch packet.
            if let Some(last) = self.packets.last() {
                let addr = last[32];
                let val = (u64::from(last[35]) << 32) | u64::from(last[34]);
                if addr == 0x0740_0040 { self.fence64 = val; } else { self.fence0 = val; }
                self.irqs += 1;
            }
        }
    }
    let mut io = StreamIo { fence0: 0, fence64: 0, packets: Vec::new(), clock: 0, irqs: 0 };
    let mut q = rcs::Queue::default();
    for seq in 1..=16u64 {
        q.submit_stream(&mut io, 0x10_0000, 0x0740_0000, seq).unwrap();
    }
    assert_eq!(q.stream_depth(), 16);
    assert!(q.needs_flush());
    // Pipelined packets omit the per-batch 0x101010a1 cache drain.
    assert!(io.packets[0][18..30].iter().all(|&w| w == 0));
    // 17th concurrent submission is rejected until at least one retires.
    assert_eq!(q.submit_stream(&mut io, 0x10_0000, 0x0740_0000, 17), Err(rcs::Error::Protocol(rcs::Failure::Pending)));
    // Advance fence to 10 -> 10 batches retire, 6 remain in-flight.
    io.fence0 = 10;
    io.irqs = 4;
    assert_eq!(q.poll_stream(&mut io).unwrap(), 10);
    assert_eq!(q.stream_depth(), 6);
    assert_eq!(io.irqs, 0);
    // Enqueue 17 now succeeds.
    q.submit_stream(&mut io, 0x10_0000, 0x0740_0000, 17).unwrap();
    assert_eq!(q.stream_depth(), 7);
    // Flush & drain retires 17 and emits one standalone 0x101010a1 cache drain packet.
    assert_eq!(q.flush_and_drain_stream(&mut io, 0x0740_0040, 64).unwrap(), 17);
    assert_eq!(q.stream_depth(), 0);
    assert!(!q.needs_flush());
    assert_eq!(q.last_sequence(), Some(17));
    let flush_pkt = io.packets.last().unwrap();
    assert_eq!(flush_pkt[24], 0x7a00_0204);
    assert_eq!(flush_pkt[25], 0x1010_10a1);
}

#[test]
fn ppgtt_maps_and_unmaps_2m_hugepages_and_splits_on_partial_unmap() {
    use ppgtt::{LiveTree, Mapping, PAGE, ScratchTables};
    let dma = 0x1000_0000u64;
    let mut arena = vec![0u8; 64 * PAGE];
    let scratch = ScratchTables {
        page_dma: 0x0800_0000,
        pt_dma: 0x0800_1000,
        pd_dma: 0x0800_2000,
        pdp_dma: 0x0800_3000,
    };
    let mut tree = LiveTree::new(1, 64);
    tree.set_scratch(Some(scratch));
    let mut dirty = Vec::new();
    tree.rebuild(&mut arena, dma, &[], None, &mut dirty).unwrap();

    let two_m = 2 * 1024 * 1024u64;
    let gpu = 0x4000_0000u64; // 2 MiB aligned
    let phys = 0x2000_0000u64; // 2 MiB aligned
    // Map a 4 MiB aligned buffer with PAT[1] (WC): must use 2 MiB leaf PDEs (PS=1, bit 7)
    // and touch only PML4 -> PDP -> PD (3 dirty pages), NOT 2 leaf PTs.
    let m = Mapping { gpu, dma: phys, bytes: 2 * two_m, writable: true, pat: 1 };
    tree.map_incremental(&mut arena, dma, m, &mut dirty).unwrap();
    assert_eq!(dirty.len(), 3); // PML4(0), PDP(1), PD(2) only — zero PT pages!

    let word = |a: &[u8], i: usize| u64::from_le_bytes(a[i * 8..i * 8 + 8].try_into().unwrap());
    let e0 = word(&arena, ((gpu >> 39) & 511) as usize);
    let pdp = ((e0 & !4095) - dma) as usize / PAGE;
    let e1 = word(&arena, pdp * 512 + ((gpu >> 30) & 511) as usize);
    let pd = ((e1 & !4095) - dma) as usize / PAGE;
    let pde0 = word(&arena, pd * 512 + ((gpu >> 21) & 511) as usize);
    let pde1 = word(&arena, pd * 512 + (((gpu + two_m) >> 21) & 511) as usize);
    // PAT[1] = bit 3, PS_2M = bit 7, RW = bit 1, Present = bit 0 -> 0x8b
    assert_eq!(pde0, phys | 0x8b);
    assert_eq!(pde1, (phys + two_m) | 0x8b);

    // Partial unmap of 4 KiB inside the second 2 MiB slot must split that PDE into a 4 KiB PT.
    tree.unmap_incremental(&mut arena, dma, gpu + two_m + 4096, 4096, &mut dirty).unwrap();
    let pde1_after = word(&arena, pd * 512 + (((gpu + two_m) >> 21) & 511) as usize);
    assert_eq!(pde1_after & (1 << 7), 0); // now points to a 4 KiB PT
    let split_pt = ((pde1_after & !4095) - dma) as usize / PAGE;
    assert_eq!(word(&arena, split_pt * 512 + 0), (phys + two_m) | 0x0b); // untouched 4 KiB page
    assert_eq!(word(&arena, split_pt * 512 + 1), scratch.page_dma | 3);   // unmapped page -> scratch
    assert_eq!(word(&arena, split_pt * 512 + 2), (phys + two_m + 8192) | 0x0b);

    // Full unmap of the first 2 MiB slot restores scratch PD entry directly without allocating a PT.
    tree.unmap_incremental(&mut arena, dma, gpu, two_m, &mut dirty).unwrap();
    assert_eq!(dirty, vec![pd]);
    assert_eq!(word(&arena, pd * 512 + ((gpu >> 21) & 511) as usize), scratch.pt_dma | 3);
    assert_eq!(tree.page_counts(), (0, 511));

    // Unmapping the remaining 4 KiB entries in the second 2 MiB slot collapses its private
    // 4 KiB PT back to scratch so a subsequent 2 MiB mapping in that slot uses a 2 MiB PDE.
    tree.unmap_incremental(&mut arena, dma, gpu + two_m, 4096, &mut dirty).unwrap();
    tree.unmap_incremental(&mut arena, dma, gpu + two_m + 8192, two_m - 8192, &mut dirty).unwrap();
    assert_eq!(tree.page_counts(), (0, 0));
    assert_eq!(word(&arena, pd * 512 + (((gpu + two_m) >> 21) & 511) as usize), scratch.pt_dma | 3);

    let reused = Mapping { gpu: gpu + two_m, dma: phys + two_m, bytes: two_m, writable: true, pat: 1 };
    tree.map_incremental(&mut arena, dma, reused, &mut dirty).unwrap();
    assert_eq!(tree.page_counts(), (1, 0));
    assert_eq!(word(&arena, pd * 512 + (((gpu + two_m) >> 21) & 511) as usize), (phys + two_m) | 0x8b);
}

#[test]
fn panther_lake_pat_mocs_workarounds_and_lrc_contract() {
    #[derive(Default)]
    struct PtlBus { writes: Vec<(u32, u32)>, now: u64 }
    impl upload::Bus for PtlBus {
        type Fault = ();
        fn read(&mut self, r: u32) -> Result<u32, ()> { Ok(if r == 0xfd0 { 1 } else { 0 }) }
        fn write(&mut self, r: u32, v: u32) -> Result<(), ()> { self.writes.push((r, v)); Ok(()) }
        fn publish(&mut self) {}
        fn now_ns(&mut self) -> u64 { self.now += 1000; self.now }
        fn relax(&mut self) {}
    }
    let mut bus = PtlBus::default();
    gt::setup_pat_for(&mut bus, 0xb080).unwrap();
    assert!(bus.writes.contains(&(0x4800, 0x0c)));
    assert!(bus.writes.contains(&(0x4804, 0x3c)));
    assert!(bus.writes.contains(&(0x480c, 0x0e)));
    assert!(bus.writes.contains(&(0x4810, 0x0f)));
    assert!(bus.writes.contains(&(0x4820, 0x3e))); // XE2_PAT_PTA
    assert!(bus.writes.contains(&(0x47fc, 0x03))); // XE2_PAT_ATS

    bus.writes.clear();
    gt::setup_mocs_for(&mut bus, 0xb080).unwrap();
    assert!(bus.writes.contains(&(0x4000, 0x0c)));
    assert!(bus.writes.contains(&(0x4004, 0x10c)));
    assert!(bus.writes.contains(&(0x400c, 0x13c)));
    assert!(bus.writes.contains(&(0x4010, 0x100)));
    assert!(!bus.writes.iter().any(|&(r, _)| (0xb020..0xb040).contains(&r)));

    bus.writes.clear();
    gt::apply_rcs_workarounds_for(&mut bus, 0xb080).unwrap();
    assert!(bus.writes.contains(&(0x24d0, 0x6210)));
    assert!(bus.writes.contains(&(0x24d4, 0x62a8)));
    assert!(bus.writes.contains(&(0x6208, 0x0020_0020)));
    assert!(bus.writes.contains(&(0x7300, 0x1020_1020)));
    assert!(bus.writes.contains(&(0x731c, 0x2000_2000)));
    assert!(bus.writes.contains(&(0xe194, 0x0040_0040)));
    assert!(bus.writes.contains(&(0xe4c4, 0x0040_0040)));
    assert!(bus.writes.contains(&(0xe5f4, 0x1000_1000)));
    // Must never issue hardcoded unicast (0, 0) steering reads on Xe3.
    assert!(!bus.writes.contains(&(0xfd4, 0)));

    let mut rcs_image = vec![0u8; lrc::BYTES];
    let lrca = lrc::initialize(&mut rcs_image, lrc::GGTT, lrc::RING_GGTT, lrc::RING_BYTES, 0x20000, 30, 0).unwrap();
    assert_eq!(lrca, lrc::GGTT as u32 | 0x119);
    // Xe3 group 2 carries 0x23ac and 0x2108, and still retains the predication helper.
    let reg_at = |buf: &[u8], dword: usize| u32::from_le_bytes(buf[4096 + dword * 4..4096 + dword * 4 + 4].try_into().unwrap());
    assert_eq!(reg_at(&rcs_image, 0x24), 0x23ac);
    assert_eq!(reg_at(&rcs_image, 0x26), 0x2108);
    let helper_first = u32::from_le_bytes(rcs_image[lrc::INDIRECT + 2048..lrc::INDIRECT + 2052].try_into().unwrap());
    assert_ne!(helper_first, 0);

    let mut vcs_image = vec![0u8; lrc::VCS_BYTES];
    let vcs_lrca = lrc::initialize_vcs0_for(&mut vcs_image, 0x0720_0000, 0x0730_0000, 0x20000, true).unwrap();
    assert_eq!(vcs_lrca, 0x0720_0000 | 0x119);
}
