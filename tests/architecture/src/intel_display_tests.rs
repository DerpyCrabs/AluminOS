#[path = "../../../kernel/src/intel_display_timing.rs"]
mod intel_display_timing;
use intel_display_timing as timing;
use aluminos_display::edid::Timing;
use timing::{Error, Timings};
#[path = "../../../kernel/src/intel_guc_firmware.rs"]
mod intel_guc_firmware;
#[path = "../../../kernel/src/intel_guc_upload.rs"]
mod intel_guc_upload;
#[path = "../../../kernel/src/intel_gmbus.rs"]
mod gmbus;
#[path = "../../../kernel/src/intel_display_power.rs"]
mod intel_display_power;
use intel_display_power as power;
#[path = "../../../kernel/src/intel_c10_bus.rs"]
mod c10;

fn monitor() -> Timing {
    // Observed HDMI DTD on Mind, independent of any register encoder.
    Timing { pixel_clock_hz: 164_820_000, width: 1920, height: 1280,
        htotal: 2050, hsync_start: 1968, hsync_end: 2000,
        vtotal: 1340, vsync_start: 1283, vsync_end: 1289,
        hsync_positive: true, vsync_positive: false }
}

#[test]
fn hdmi_selection_preserves_order_among_usable_advertised_modes() {
    let native = monitor();
    let alternate = Timing { pixel_clock_hz: 148_500_000, ..native };
    let wrong_clock = Timing { pixel_clock_hz: 1, ..native };
    let wrong_extent = Timing { height: 1080, ..native };
    assert_eq!(timing::select_mode([wrong_clock, wrong_extent, native, alternate]).unwrap().0, native);
    assert_eq!(timing::select_mode([alternate, native]).unwrap().0, alternate);
    assert!(timing::select_mode([wrong_extent, wrong_clock]).is_none());
    assert!(timing::select_mode([]).is_none());
}

#[test]
fn hdmi_timing_uses_modern_vblank_contract_and_no_enable_writes() {
    assert_eq!(Timings::new(monitor()).unwrap().hdmi_b_function(), 0x90010006);
    assert_eq!(Timings::new(monitor()).unwrap().pipe_a(), [
        (0x6007c, 0), (0x60028, 0),
        (0x60000, 0x0801_077f), (0x60004, 0x0801_077f),
        (0x60008, 0x07cf_07af), (0x6000c, 0x053b_04ff),
        (0x60010, 0x053b_0000), (0x60014, 0x0508_0502),
        (0x6001c, 0x077f_04ff),
    ]);
}

#[test]
fn invalid_axis_order_and_register_overflow_reject_before_subtraction() {
    for (active, start, end, total) in [
        (0, 2, 3, 4), (10, 10, 12, 14), (10, 9, 12, 14),
        (10, 11, 11, 14), (10, 12, 11, 14), (10, 11, 15, 14),
        (10, 11, 12, 65537), (u32::MAX, 1, 2, 3),
    ] {
        let mut m = monitor();
        (m.width, m.hsync_start, m.hsync_end, m.htotal) = (active, start, end, total);
        assert_eq!(Timings::new(m), Err(Error::Horizontal));
        let mut m = monitor();
        (m.height, m.vsync_start, m.vsync_end, m.vtotal) = (active, start, end, total);
        assert_eq!(Timings::new(m), Err(Error::Vertical));
    }
    let mut m = monitor(); m.pixel_clock_hz = 0;
    assert_eq!(Timings::new(m), Err(Error::Clock));
}

#[test]
fn maximum_encoded_total_is_not_truncated_and_sync_may_end_at_blank_end() {
    let mut m = monitor();
    m.htotal = 65536; m.hsync_end = 65536;
    m.vtotal = 65536; m.vsync_end = 65536;
    let writes = Timings::new(m).unwrap().pipe_a();
    assert_eq!(writes[2].1, 0xffff_077f);
    assert_eq!(writes[4].1, 0xffff_07af);
    assert_eq!(writes[5].1, 0xffff_04ff);
    assert_eq!(writes[7].1, 0xffff_0502);
}

#[derive(Default)]
struct Ddc {
    writes: Vec<(u32,u32)>,
    remaining: usize,
    status: u32,
    data_reads: usize,
    reads: usize,
    failure_at: Option<usize>,
    nack_at: Option<usize>,
    stuck: bool,
    tick: u64,
    backwards: bool,
}
impl intel_guc_upload::Bus for Ddc {
    type Fault = u8;
    fn read(&mut self, register: u32) -> Result<u32,u8> {
        self.reads += 1;
        if self.failure_at == Some(self.reads) { return Err(7); }
        if self.nack_at == Some(self.data_reads) && register == 0xc5108 && self.remaining != 0 {
            self.status = 1 << 10; self.remaining = 0;
        }
        match register {
            0xc5108 => Ok(if self.stuck && self.reads > 1 { 1 << 9 } else { self.status }),
            0xc510c => {
                assert!(self.remaining > 0);
                let base = (self.data_reads * 4) as u8;
                self.data_reads += 1; self.remaining -= 1;
                if self.remaining == 0 { self.status = (1 << 14) | (1 << 9); }
                Ok(u32::from_le_bytes([base, base+1, base+2, base+3]))
            },
            _ => panic!("unexpected read {register:x}"),
        }
    }
    fn write(&mut self, register: u32, value: u32) -> Result<(),u8> {
        self.writes.push((register,value));
        if register == 0xc5104 {
            if value & (1 << 30) != 0 {
                if value & (4 << 25) != 0 { self.status = 0; }
                else if value & 1 != 0 {
                    self.remaining = 32; self.status = (1 << 11) | (1 << 9);
                } else { self.status = (1 << 14) | (1 << 9); }
            } else if value == 1 << 31 {
                assert_eq!(self.status & (1 << 9),0,"must not clear an active bus");
                self.status = 0;
            }
        }
        Ok(())
    }
    fn publish(&mut self) {}
    fn now_ns(&mut self) -> u64 {
        if self.backwards { let old=self.tick;self.tick=self.tick.saturating_sub(1);old }
        else { self.tick }
    }
    fn relax(&mut self) {}
}

#[test]
fn ddc_reads_exact_edid_block_and_stops_before_deselecting() {
    for block in [0,1,2,15] {
        let mut io=Ddc::default();
        let bytes=gmbus::read_block(&mut io,2,block).unwrap();
        assert_eq!(bytes,core::array::from_fn(|i|i as u8));
        assert_eq!(io.data_reads,32);
        let commands:Vec<u32>=io.writes.iter().filter(|w|w.0==0xc5104).map(|w|w.1).collect();
        let read = if block%2 == 0 {0x4680_00a1} else {0x4680_80a1};
        let expected=if block>=2 {vec![0x4201_0060,read,0x4800_0000]} else {vec![read,0x4800_0000]};
        assert_eq!(commands,expected);
        assert_eq!(io.writes.last(),Some(&(0xc5100,0)));
        assert_eq!(io.writes.iter().filter(|w|w.0==0xc510c).copied().collect::<Vec<_>>(),
            if block>=2 {vec![(0xc510c,u32::from(block/2))]} else {vec![]});
    }
}

#[test]
fn ddc_invalid_pin_block_and_busy_controller_never_mutate_hardware() {
    for pin in [0,6,8,13,255] {
        let mut io=Ddc::default();assert_eq!(gmbus::read_block(&mut io,pin,0),Err(gmbus::Error::Pin));
        assert_eq!(io.reads,0);assert!(io.writes.is_empty());
    }
    let mut io=Ddc::default();assert_eq!(gmbus::read_block(&mut io,2,16),Err(gmbus::Error::Block));
    assert_eq!(io.reads,0);
    for (status,error) in [(1<<9,gmbus::Error::Busy),(u32::MAX,gmbus::Error::Unavailable)] {
        let mut io=Ddc{status,..Default::default()};
        assert_eq!(gmbus::read_block(&mut io,2,0),Err(error));assert!(io.writes.is_empty());
    }
}

#[test]
fn ddc_nack_discards_partial_data_and_resets_only_after_idle() {
    for index in [0,1,16,31] {
        let mut io=Ddc{nack_at:Some(index),..Default::default()};
        assert_eq!(gmbus::read_block(&mut io,2,0),Err(gmbus::Error::Nack));
        assert_eq!(io.data_reads,index);
        assert!(io.writes.ends_with(&[(0xc5104,0x8000_0000),(0xc5104,0),(0xc5100,0)]));
    }
}

#[test]
fn ddc_stalled_clock_still_bounds_active_bus_without_unsafe_clear() {
    let mut io=Ddc{stuck:true,..Default::default()};
    assert_eq!(gmbus::read_block(&mut io,2,0),Err(gmbus::Error::Timeout(1<<9)));
    assert!(io.reads<=200_003);
    assert!(!io.writes.contains(&(0xc5104,0x8000_0000)));
    assert_eq!(io.writes.last(),Some(&(0xc5100,0)));
}

#[test]
fn ddc_backwards_clock_and_mmio_fault_do_not_publish_partial_edid() {
    let mut io=Ddc{backwards:true,tick:100,..Default::default()};
    assert_eq!(gmbus::read_block(&mut io,2,0),Err(gmbus::Error::Clock));
    assert_eq!(io.writes.last(),Some(&(0xc5100,0)));
    let mut io=Ddc{failure_at:Some(4),..Default::default()};
    // The failed transfer leaves ACTIVE set; cleanup must fail rather than
    // pretending a partially read block or controller reset succeeded.
    assert_eq!(gmbus::read_block(&mut io,2,0),Err(gmbus::Error::Timeout((1<<11)|(1<<9))));
    assert_eq!(io.data_reads,1);
    assert!(!io.writes.contains(&(0xc5104,0x8000_0000)));
}

struct Wells {
    regs:std::collections::BTreeMap<u32,u32>,
    writes:Vec<(u32,u32)>,
    acknowledge:bool,
    stride_read_bits:u32,
    dc_stale:usize,
    reads:usize,
}
impl Default for Wells {
    fn default()->Self {Self {
        regs:[(0x45404,0),(0x45504,0x00300003),(0x42000,0x0c200000)].into(),
        writes:vec![],acknowledge:true,stride_read_bits:0,dc_stale:0,reads:0,
    }}
}
impl intel_guc_upload::Bus for Wells {
    type Fault=u8;
    fn read(&mut self,r:u32)->Result<u32,u8> {
        self.reads+=1;
        if r==0x45504 && !self.writes.is_empty() && self.dc_stale>0 {
            self.dc_stale-=1;return Ok(3);
        }
        let value = *self.regs.get(&r).unwrap_or(&0);
        Ok(if r == 0x70188 {value | self.stride_read_bits} else {value})
    }
    fn write(&mut self,r:u32,v:u32)->Result<(),u8> {
        self.writes.push((r,v));
        let v=if r==0x45404 && self.acknowledge {
            (v&!0x401)|((v&0x802)>>1)
        }else if r==0x45234 {v & !(1<<31)}else if matches!(r,0x45008 | 0x44fe8 | 0x44300 | 0x44304 | 0x46070) && self.acknowledge {(v & !(1<<30)) | ((v & (1<<31))>>1)}else{v};
        self.regs.insert(r,v);Ok(())
    }
    fn publish(&mut self) {}
    fn now_ns(&mut self)->u64 {0}
    fn relax(&mut self) {}
}

#[test]
fn pipe_timing_writes_require_an_idle_transcoder() {
    let mut bus = Wells::default();
    let power = power::Power::acquire(&mut bus).unwrap();
    let timings = Timings::new(monitor()).unwrap();
    bus.writes.clear();
    for active in [1 << 31, 1 << 30] {
        bus.regs.insert(0x70008, active);
        assert_eq!(power.program_pipe_a(&mut bus, timings), Err(power::Error::Active));
        assert!(bus.writes.is_empty());
    }
    bus.regs.insert(0x70008, 0);
    power.program_pipe_a(&mut bus, timings).unwrap();
    assert_eq!(bus.writes, timings.pipe_a());
}

#[test]
fn display_power_acquires_fused_wells_in_order_and_preserves_other_requests() {
    let mut io=Wells::default();io.regs.insert(0x45404,0x8000);
    let owned=power::Power::acquire(&mut io).unwrap();
    assert_eq!(io.regs[&0x45404],0x8c03);
    assert_eq!(io.regs[&0x45504],0);
    assert_eq!(io.regs[&0x46408]&0x50,0x50);
    let requests:Vec<_>=io.writes.iter().filter(|w|w.0==0x45404).copied().collect();
    assert_eq!(requests,vec![(0x45404,0x8002),(0x45404,0x8803)]);
    owned.release(&mut io).unwrap();
    assert_eq!(io.regs[&0x45404],0x8000);
    assert_eq!(io.regs[&0x45504],0); // do not restore an unowned DMC policy
}

#[test]
fn display_power_preserves_inherited_requests_and_retries_stale_dc_state() {
    let mut io=Wells{dc_stale:2,..Default::default()};
    io.regs.insert(0x45404,0x803);
    let owned=power::Power::acquire(&mut io).unwrap();
    let before=io.writes.len();owned.release(&mut io).unwrap();
    assert_eq!(io.writes.len(),before);
    assert_eq!(io.regs[&0x45404]&0x802,0x802);
    assert!(io.writes.iter().filter(|w|w.0==0x45504).count()>=4);
}

#[test]
fn display_power_missing_fuses_and_frozen_ack_never_advance_to_pipe_a() {
    let mut io=Wells::default();io.regs.insert(0x42000,0);
    assert!(matches!(power::Power::acquire(&mut io),Err(power::Error::Timeout{register:0x42000,..})));
    assert!(!io.writes.iter().any(|w|w.0==0x45404));
    assert!(io.reads<100_020);
    let mut io=Wells{acknowledge:false,..Default::default()};
    assert!(matches!(power::Power::acquire(&mut io),Err(power::Error::Timeout{register:0x45404,..})));
    assert!(!io.writes.iter().any(|w|w.0==0x45404 && w.1&0x800!=0));
}

#[test]
fn display_power_does_not_release_live_pipe_port_or_pll() {
    for (register,value) in [(0x70008,1<<31),(0x70008,1<<30),(0x64100,1<<31),
        (0x641e0,1<<31),(0x641e0,1<<30),(0x641e0,1<<27),(0x641e0,1<<26),(0x641e0,1<<29),(0x641e0,1<<28),(0x641e0,1<<25),(0x641e0,1<<24)] {
        let mut io=Wells::default();let owned=power::Power::acquire(&mut io).unwrap();
        io.regs.insert(register,value);let before=io.writes.len();
        assert_eq!(owned.release(&mut io),Err(power::Error::Active));
        assert_eq!(before,io.writes.len());
    }
}

#[test]
fn display_power_unavailable_mmio_and_unstable_dmc_are_bounded() {
    let mut io=Wells::default();io.regs.insert(0x45404,u32::MAX);
    assert!(matches!(power::Power::acquire(&mut io),Err(power::Error::Unavailable(0x45404))));
    assert!(io.writes.is_empty());
    let mut io=Wells{dc_stale:1000,..Default::default()};
    assert!(matches!(power::Power::acquire(&mut io),Err(power::Error::Timeout{register:0x45504,..})));
    assert!(!io.writes.iter().any(|w|w.0==0x45404));
    assert!(io.reads<110);
}


#[derive(Default)]
struct Messages {
    wells: Wells,
    reply: Option<u32>,
    stuck_reset: bool,
    stuck_pending: bool,
    missing_ack: bool,
    freeze_refclk: bool,
    freeze_lanes: bool,
    reads: usize,
}
impl intel_guc_upload::Bus for Messages {
    type Fault=u8;
    fn read(&mut self, r:u32)->Result<u32,u8> {
        self.reads+=1;
        self.wells.read(r)
    }
    fn write(&mut self,r:u32,v:u32)->Result<(),u8> {
        self.wells.writes.push((r,v));
        if r==0x64148 || r==0x6414c {
            let old=*self.wells.regs.get(&r).unwrap_or(&0);
            self.wells.regs.insert(r,old&!(v&0x80008000));
        } else if r==0x64140 || r==0x64144 {
            if v==0x8000 {
                self.wells.regs.insert(r,if self.stuck_reset {v}else{0});
            } else {
                self.wells.regs.insert(r,if self.stuck_pending {v}else{0});
                let command=(v>>27)&15;
                let reply=self.reply.unwrap_or(match command {
                    3=>0xa05a0000, 2=>0xa8000000, 1=>0, _=>panic!("invalid command"),
                });
                self.wells.regs.insert(r+8,if self.missing_ack {0}else{reply});
            }
        } else if r==0x64104 {
            self.wells.regs.insert(r,(v & !(1 << 28)) | ((v & (1 << 29)) >> 1));
        } else if r==0x70008 {
            self.wells.regs.insert(r,(v & !(1<<30)) | ((v & (1<<31)) >> 1));
        } else if r==0x64108 {
            let value=if self.freeze_lanes {v}else{(v&!0x33000000)|((v&0xc0000000)>>2)};
            self.wells.regs.insert(r,value);
        } else if r==0x641e0 {
            let value=if self.freeze_refclk {v}else{(v&!0x55000000)|((v&0xaa000000)>>1)};
            self.wells.regs.insert(r,value);
        } else { self.wells.regs.insert(r,v); }
        Ok(())
    }
    fn publish(&mut self) {}
    fn now_ns(&mut self)->u64 {0}
    fn relax(&mut self) {}
}
fn phy_owner()->power::Power { power::Power::acquire(&mut Wells::default()).unwrap() }
fn messages()->Messages {
    let mut m=Messages::default();m.wells.regs.insert(0x45504,0);m.wells.regs.insert(0x64104,1<<24);m.wells.regs.insert(0x46070,0xc000001c);m
}

#[test]
fn surface_latch_observation_releases_the_bus_while_front_buffer_is_unchanged() {
    let owner=phy_owner();
    let mut bus=messages();
    let requested=0x08001000;
    bus.wells.regs.insert(0x701ac,0x08000000);
    let state=c10::Phy::new(&mut bus,&owner).unwrap().suspend();
    let reads=bus.reads;
    let mut phy=state.resume(&mut bus,&owner);
    assert!(!phy.poll_surface(requested,c10::PlaneLayout::Tile4,8192).unwrap());
    let state=phy.suspend();
    assert_eq!(bus.reads,reads+1);
    bus.wells.regs.insert(0x701ac,requested|1);
    assert!(state.resume(&mut bus,&owner).poll_surface(requested,c10::PlaneLayout::Tile4,8192).unwrap());
}

#[test]
fn c10_reads_require_fresh_ack_and_reset_before_publishing_data() {
    let owner=phy_owner();let mut m=messages();
    // Stale data must be acknowledged before starting the new transaction.
    m.wells.regs.insert(0x6414c,0xa0990000);
    let mut phy=c10::Phy::new(&mut m,&owner).unwrap();
    assert_eq!(phy.read(1,0xc01),Ok(0x5a));
    assert_eq!(m.wells.regs[&0x64144],0);
    assert_eq!(m.wells.regs[&0x6414c]&0x80008000,0);
    assert_eq!(&m.wells.writes[2..],&[
        (0x6414c,0xa0998000),(0x64144,0x98000c01),
        (0x64144,0x8000),(0x6414c,0xa05a8000),
    ]);
}

#[test]
fn c10_committed_and_uncommitted_writes_have_distinct_ack_contracts() {
    let owner=phy_owner();let mut m=messages();
    let mut phy=c10::Phy::new(&mut m,&owner).unwrap();
    assert_eq!(phy.write(0,0xc00,0x67,true),Ok(()));
    assert_eq!(phy.write(1,0xc02,0x89,false),Ok(()));
    assert!(m.wells.writes.contains(&(0x64140,0x90670c00)));
    assert!(m.wells.writes.contains(&(0x64144,0x88890c02)));
}

#[test]
fn c10_wrong_ack_and_phy_error_never_become_register_data() {
    let owner=phy_owner();
    for reply in [0xa8000000,0xa05a8000] {
        let mut m=messages();m.reply=Some(reply);
        let mut phy=c10::Phy::new(&mut m,&owner).unwrap();
        assert_eq!(phy.read(0,0xc00),Err(c10::Error::Response(reply)));
        assert!(m.wells.writes.contains(&(0x64140,0x8000)));
    }
    let mut m=messages();m.reply=Some(0xa0000000);
    assert_eq!(c10::Phy::new(&mut m,&owner).unwrap().write(0,0xc00,3,true),
        Err(c10::Error::Response(0xa0000000)));
}

#[test]
fn c10_stalled_ack_and_reset_are_bounded_even_without_a_clock() {
    let owner=phy_owner();
    let mut m=messages();m.missing_ack=true;
    assert_eq!(c10::Phy::new(&mut m,&owner).unwrap().read(0,0xc00),Err(c10::Error::Timeout { register:0x64148,mask:1<<31,expected:1<<31,observed:0 }));
    assert!(m.reads<100_030);
    let mut m=messages();m.stuck_reset=true;
    // A valid read response is not enough if settling fails.
    assert_eq!(c10::Phy::new(&mut m,&owner).unwrap().read(0,0xc00),Err(c10::Error::Timeout { register:0x64140,mask:0x8000,expected:0,observed:0x8000 }));
    assert!(m.reads<100_030);
    let mut m=messages();m.wells.regs.insert(0x64140,1<<31);
    assert_eq!(c10::Phy::new(&mut m,&owner).unwrap().read(0,0xc00),Err(c10::Error::Timeout { register:0x64140,mask:1<<31,expected:0,observed:1<<31 }));
    assert!(!m.wells.writes.iter().any(|&(r,v)|r==0x64140&&v&(1<<31)!=0));
}

#[test]
fn c10_rejects_invalid_addresses_and_active_power_saving_without_commands() {
    let owner=phy_owner();let mut m=messages();
    let mut phy=c10::Phy::new(&mut m,&owner).unwrap();
    assert_eq!(phy.read(2,0xc00),Err(c10::Error::Address));
    assert_eq!(phy.read(0,0x1000),Err(c10::Error::Address));
    assert_eq!(m.wells.writes.len(),2);
    for (register,value) in [(0x45504,1),(0x60800,1<<31),(0x63900,1<<31),(0x45504,u32::MAX)] {
        let mut m=messages();m.wells.regs.insert(register,value);
        assert!(c10::Phy::new(&mut m,&owner).is_err());
        assert!(m.wells.writes.is_empty());
    }
}

#[test]
fn c10_snapshot_includes_analog_pll_bytes_and_restores_access_control() {
    let owner=phy_owner();let mut m=messages();
    let values=c10::Phy::new(&mut m,&owner).unwrap().snapshot().unwrap();
    assert_eq!(values,[0x5a;22]);
    let reads:Vec<_>=m.wells.writes.iter().filter(|&&(r,v)|r==0x64140&&(v>>27)&15==3)
        .map(|&(_,v)|v&0xfff).collect();
    let expected:Vec<_>=std::iter::once(0xc70).chain(0xc00..=0xc13).chain([0xc20,0xc30]).collect();
    assert_eq!(reads,expected);
    let control:Vec<_>=m.wells.writes.iter().filter(|&&(r,v)|r==0x64140&&(v>>27)&15==2)
        .map(|&(_,v)|v).collect();
    assert_eq!(control,vec![0x905e0c70,0x905a0c70]);
}

#[test]
fn c10_lane_lifecycle_requests_refclk_but_never_enables_pll_or_transmitter() {
    let owner=phy_owner();let mut m=messages();
    let mut phy=c10::Phy::new(&mut m,&owner).unwrap();
    phy.ready().unwrap();
    phy.snapshot().unwrap();
    phy.disable().unwrap();
    assert_eq!(m.wells.regs[&0x641e0]&0xffff0000,0);
    assert_eq!(m.wells.regs[&0x64108]&0x00ff0000,0x00990000);
    assert!(!m.wells.writes.iter().any(|&(r,v)|
        (r==0x641e0&&v&0x88000000!=0)||(r==0x64100&&v&0x80000000!=0)));
    let request=m.wells.writes.iter().position(|&(r,v)|r==0x641e0&&v&0x20000000!=0).unwrap();
    let release=m.wells.writes.iter().rposition(|&(r,v)|r==0x641e0&&v&0x20000000==0).unwrap();
    let reads=m.wells.writes.iter().position(|&(r,v)|r==0x64140&&v>>27==19).unwrap();
    assert!(request<reads&&reads<release);
}

#[test]
fn c10_missing_lane_or_refclk_ack_stops_before_register_transactions() {
    let owner=phy_owner();
    for refclk in [false,true] {
        let mut m=messages();m.freeze_refclk=refclk;m.freeze_lanes=!refclk;
        let result=c10::Phy::new(&mut m,&owner).unwrap().ready();
        let Err(c10::Error::Timeout {register,mask,expected,observed})=result else {panic!("missing handshake timeout")};
        assert_eq!(register,if refclk {0x641e0}else{0x64108});
        assert_ne!(observed & mask,expected);
        if refclk {
            assert_eq!(m.wells.regs[&0x641e0] & 0x33000000, 0);
            assert_eq!(m.wells.regs[&0x64108] & 0xf0000000, 0);
        }
        assert!(!m.wells.writes.iter().any(|&(r,_)|r==0x64140));
        assert!(m.reads<100_100);
    }
    let mut m=messages();m.wells.regs.insert(0x641e0,1<<31);
    assert_eq!(c10::Phy::new(&mut m,&owner).unwrap().ready(),Err(c10::Error::Active));
    assert_eq!(m.wells.writes.len(),2);
    assert_eq!(c10::Phy::new(&mut m,&owner).unwrap().disable(),Err(c10::Error::Active));
}

#[test]
fn c10_post_flr_core_clock_bypass_rejects_before_lane_reset() {
    let owner=phy_owner();
    for clock in [0x1c,0x8000001c,0x4000001c] {
        let mut m=messages();m.wells.regs.insert(0x46070,clock);
        assert_eq!(c10::Phy::new(&mut m,&owner).unwrap().ready(),Err(c10::Error::CoreClock));
        assert_eq!(m.wells.writes.len(),2); // only message timers, no lanes or clocks
    }
}

#[test]
fn cdclk_snapshot_preserves_reference_straps_and_squash_waveform() {
    let mut io = Wells::default();
    io.regs.insert(0x51004, 2 << 29);
    io.regs.insert(0x46008, 0x8f00ad5a);
    let snapshot = power::snapshot(&mut io).unwrap();
    assert!(snapshot.contains(&(0x51004, 2 << 29)));
    assert!(snapshot.contains(&(0x46008, 0x8f00ad5a)));
    assert!(io.writes.is_empty());
}

#[test]
fn cdclk_qualifies_lock_and_restores_bypass_after_lock_timeout() {
    for ack in [true, false] {
        let mut io=Wells::default();
        let power=power::Power::acquire(&mut io).unwrap();
        io.acknowledge=ack;
        for (r,v) in [(0x51004,2<<29),(0x46070,28),(0x46000,0x380158),(0x46008,0x8f00ad5a)] {
            io.regs.insert(r,v);
        }
        let result=power::with_core_clock(&mut io,&power,|bus,_| { assert_eq!(bus.regs[&0x46070],0xc0000010); });
        if ack {assert_eq!(result,Ok((0xc0000010,())));}
        else {assert!(matches!(result,Err(power::Error::Timeout{register:0x46070,..})));}
        assert_eq!(io.regs[&0x46070],28);
        assert_eq!(io.regs[&0x46008],0x8f00ad5a);
        assert_eq!(io.regs[&0x46000],0x380158);
    }
}

#[test]
fn c10_tmds_feedback_reconstructs_monitor_and_standard_clocks() {
    for hz in [25_000_000, 27_027_000, 74_250_000, 148_500_000, 164_820_000, 594_000_000, 600_000_000] {
        let d=timing::TmdsDividers::for_clock(hz).unwrap();
        let scale=65536u128*65535;
        let feedback=(16+u128::from(d.multiplier)/2)*scale
            +u128::from(d.quotient)*65535+u128::from(d.remainder);
        let divisor=(10u128<<d.tx_shift)*scale;
        let decoded=(2*38_400_000*feedback+divisor/2)/divisor;
        assert_eq!(decoded,u128::from(hz));
    }
    let standard=timing::TmdsDividers::for_clock(27_027_000).unwrap();
    // Independent Intel C10 27027 kHz table, PLL bytes 2,11-15.
    assert_eq!((standard.multiplier,standard.quotient,standard.remainder,standard.tx_shift),
        (0xc0,0x9ccc,0xcccb,5));
    for hz in [0,24_999_999,600_000_001,u32::MAX] {
        assert!(timing::TmdsDividers::for_clock(hz).is_none());
    }
}

#[test]
fn c10_feedback_encoding_matches_integer_and_fractional_intel_tables() {
    for (hz,expected) in [
        (27_027_000, [0x34,0,0xc0,0,0,0,0,0,0x20,0xff,0xff,0xcc,0x9c,0xcb,0xcc,0x0d]),
        (28_320_000, [0x04,0,0xcc,0,0,0,0,0,0x20,0xff,0xff,0,0,0,0,0x0d]),
    ] {
        let mut image=[0;20];
        image[16..].copy_from_slice(&[8,0x8f,0x84,0x23]);
        timing::TmdsDividers::for_clock(hz).unwrap().encode_feedback(&mut image);
        assert_eq!(image[..16],expected);
        assert_eq!(image[16..],[8,0x8f,0x84,0x23]);
    }
}

#[test]
fn hdmi_pll_table_requires_exact_supported_clock_and_valid_mode() {
    let mut mode=monitor();
    let native = timing::HdmiPll::for_timing(mode).unwrap();
    assert_eq!(native.clock_khz, 164_820);
    assert_eq!(native.pll, [0xb4,0,0x8a,0,0,0,0,0,0x20,0xff,0xff,0,0xd8,0,0,0xa,8,0x8f,0x84,0x23]);
    for clock in [74_250_000,148_500_000] {
        mode.pixel_clock_hz=clock;
        let table=timing::HdmiPll::for_timing(mode).unwrap();
        assert_eq!((table.cmn,table.tx),(1,16));
        assert!(table.pll[16..20].iter().all(|v|*v!=0));
        let mut encoded=table.pll;
        timing::TmdsDividers::for_clock(clock).unwrap().encode_feedback(&mut encoded);
        // The fixed table represents the zero residual as 0/1, while the
        // computed image uses 0/65535. Both describe the same feedback.
        assert_eq!(&table.pll[9..11], &[1,0]);
        assert_eq!(&encoded[13..15], &[0,0]);
        assert_eq!(encoded[..9],table.pll[..9]);
        assert_eq!(encoded[11..],table.pll[11..]);
        mode.pixel_clock_hz+=1;
        assert!(timing::HdmiPll::for_timing(mode).is_none());
    }
    mode.pixel_clock_hz=74_250_000;
    mode.htotal=0;
    assert!(timing::HdmiPll::for_timing(mode).is_none());
}

#[test]
fn c10_hdmi_programs_all_master_bytes_with_required_commit_boundaries() {
    let owner=phy_owner();
    let mut bus=messages();
    let mut mode=monitor();
    mode.pixel_clock_hz=74_250_000;
    let image=timing::HdmiPll::for_timing(mode).unwrap();
    c10::Phy::new(&mut bus,&owner).unwrap().program_hdmi(&image).unwrap();
    let writes:Vec<_>=bus.wells.writes.iter().filter(|&&(r,v)|
        (r==0x64140 || r==0x64144) && matches!((v>>27)&15,1|2)
        && (0xc00..0xc14).contains(&(v&0xfff))).collect();
    assert_eq!(writes.len(),20);
    for (i,&&(register,value)) in writes.iter().enumerate() {
        assert_eq!(register,0x64140);
        assert_eq!(value&0xfff,0xc00+i as u32);
        assert_eq!((value>>16) as u8,image.pll[i]);
        assert_eq!((value>>27)&15,if i%4==0 {2}else{1});
    }
}

#[test]
fn c10_readback_checks_each_byte_and_reports_its_phy_address() {
    let mut mode=monitor();
    mode.pixel_clock_hz=74_250_000;
    let image=timing::HdmiPll::for_timing(mode).unwrap();
    let mut snapshot=[0;22];
    snapshot[..20].copy_from_slice(&image.pll);
    snapshot[20..].copy_from_slice(&[1,16]);
    assert_eq!(image.verify(&snapshot),Ok(()));
    for (index,address) in (0xc00..0xc14).chain([0xc20,0xc30]).enumerate() {
        let mut corrupted=snapshot;
        corrupted[index]^=0x80;
        assert_eq!(image.verify(&corrupted),Err((address,snapshot[index],corrupted[index])));
    }
}

#[test]
fn c10_hdmi_clock_requests_master_and_retires_frequency_after_powerdown() {
    let owner=phy_owner(); let mut bus=messages(); let mut mode=monitor();
    mode.pixel_clock_hz=74_250_000;
    let image=timing::HdmiPll::for_timing(mode).unwrap();
    let mut phy=c10::Phy::new(&mut bus,&owner).unwrap();
    phy.ready().unwrap();
    phy.program_hdmi(&image).unwrap();
    assert_eq!(phy.present_primary(Timings::new(mode).unwrap()),Err(c10::Error::Active));
    assert_eq!(phy.enable_hdmi_port(),Err(c10::Error::Active));
    assert_eq!(phy.set_hdmi_signal_levels(),Err(c10::Error::Active));
    assert_eq!(phy.enable_d2d(),Err(c10::Error::Active));
    assert_eq!(phy.start_hdmi_clock(&image).unwrap() & 0xff000000,0xf0000000);
    phy.route_transcoder_a_clock().unwrap();
    assert_eq!(phy.start_transcoder(Timings::new(mode).unwrap()).unwrap(),0xc0000000);
    assert_eq!(phy.enable_d2d().unwrap() & 0x30000000,0x30000000);
    // The mock replies with 0x5a to each read, including preset readback.
    assert_eq!(phy.set_hdmi_signal_levels(), Err(c10::Error::Readback {
        address:0xd80, expected:0, observed:0x1a
    }));
    phy.disable().unwrap();
    let at=|r,v|bus.wells.writes.iter().position(|&w|w==(r,v)).unwrap();
    assert!(at(0x46140,2 << 28)<at(0x46140,0));
    assert!(at(0x46140,0)<at(0x64130,0));
    assert!(at(0x64130,74250)<at(0x64130,0));
    assert_eq!(bus.wells.regs[&0x64104] & 0x30000000,0);
    assert_eq!(bus.wells.regs[&0x641e0]&0xff000000,0);
    assert_eq!(bus.wells.regs[&0x64108]&0xff0000,0x990000);
}

#[test]
fn primary_xrgb_stride_matches_the_selected_plane_layout() {
    use c10::PlaneLayout::{Linear, Tile4};
    assert_eq!(Linear.async_watermark(1920), (0x80004010, 18 << 16));
    assert_eq!(Tile4.async_watermark(1920), (0x8001003e, 122 << 16));
    assert_eq!(Linear.registers(7680, false), Some((0x84000000,120)));
    assert_eq!(Tile4.registers(7680, false), Some((0x84001400,60)));
    assert_eq!(Tile4.registers(7680, true), Some((0x84001600,60)));
    for pitch in [0,64,7681,128*4096] {
        assert_eq!(Tile4.registers(pitch, false), None);
    }
}

#[test]
fn linear_plane_accounts_for_padding_in_the_last_row() {
    let mut mode = monitor();
    mode.width = 1281;
    mode.height = 720;
    let timings = Timings::new(mode).unwrap();
    let bytes = 5184 * 720;
    assert_eq!(timings.linear_plane(bytes), Some(((719 << 16) | 1280, 5184)));
    assert_eq!(timings.linear_plane(bytes - 1), None);
    let mut bus = Wells::default();
    let power = power::Power::acquire(&mut bus).unwrap();
    power.stage_primary_surface(&mut bus, timings).unwrap();
    assert_eq!(bus.regs[&0x70188], 81);
    assert_eq!(bus.regs[&0x70190], (719 << 16) | 1280);
}

#[test]
fn primary_plane_line_time_follows_edid_and_rejects_unrepresentable_periods() {
    let mut bus = Wells::default();
    let power = power::Power::acquire(&mut bus).unwrap();
    let mut mode = monitor();
    mode.htotal = 2200;
    mode.pixel_clock_hz = 148_500_000;
    power.stage_primary_surface(&mut bus, Timings::new(mode).unwrap()).unwrap();
    assert_eq!(bus.regs[&0x45270], 119);
    mode.pixel_clock_hz = 1;
    bus.writes.clear();
    assert_eq!(power.stage_primary_surface(&mut bus, Timings::new(mode).unwrap()), Err(power::Error::Clock));
    assert!(bus.writes.is_empty());
}

#[test]
fn primary_plane_stages_retained_linear_surface_only_while_disabled() {
    let timings = Timings::new(monitor()).unwrap();
    let mut bus = Wells::default();
    let power = power::Power::acquire(&mut bus).unwrap();
    bus.regs.insert(0x70180, 1 << 31);
    bus.writes.clear();
    assert_eq!(power.stage_primary_surface(&mut bus,timings), Err(power::Error::Active));
    assert!(bus.writes.is_empty());
    bus.regs.insert(0x70180, 0);
    bus.stride_read_bits = 0x485c0000;
    power.stage_primary_surface(&mut bus,timings).unwrap();
    assert_eq!(bus.writes, [(0x45270,100),(0x70240,0x80004010),(0x7003c,0x0103ca48),(0x7026c,1 << 19),(0x701cc,1 << 13),(0x70188,120),(0x7018c,0),(0x70190,0x04ff077f),(0x701a4,0),(0x7019c,0x08000000)]);
    bus.stride_read_bits |= 1;
    assert!(matches!(power.stage_primary_surface(&mut bus,timings), Err(power::Error::Readback {register:0x70188,..})));
    let mut bytes = vec![0; timing::SCANOUT_BYTES];
    timing::initialize_scanout(&mut bytes,true);
    assert_eq!(&bytes[7680+480*4..7680+481*4], &[0,0,204,0]);
    timing::initialize_scanout(&mut bytes,false);
    assert_eq!(&bytes[..4], &[255,255,255,0]);
    assert_eq!(&bytes[7684..7688], &[0,0,204,0]);
    assert_eq!(&bytes[7680+480*4..7680+481*4], &[0,204,0,0]);
}

#[test]
fn dbuf_slice_uses_pm_demand_and_restores_previous_allocation() {
    let mut bus = Wells::default();
    let power = power::Power::acquire(&mut bus).unwrap();
    bus.regs.insert(0x7027c, 0x30002);
    let saved = power.stage_dbuf(&mut bus).unwrap();
    assert_eq!(bus.regs[&0x7027c],4050 << 16);
    assert_eq!(bus.regs[&0x45230],0x30);
    assert_eq!(bus.regs[&0x4438c],0xdc000000);
    power.retire_dbuf(&mut bus,saved).unwrap();
    assert_eq!(bus.regs[&0x7027c],0x30002);
    assert_eq!(bus.regs[&0x45230],0);
    assert_eq!(bus.regs[&0x45008],0);
}

#[test]
fn anv_frame_expands_rgba_into_native_xrgb_without_crossing_rows() {
    let mut source=vec![0;96*64*4];
    source[..4].copy_from_slice(&[1,2,3,255]);
    source[96*4..96*4+4].copy_from_slice(&[4,5,6,255]);
    let mut frame=vec![0;timing::SCANOUT_BYTES];
    timing::expand_anv_frame(&source,&mut frame);
    assert_eq!(&frame[19*4..20*4], &[3,2,1,0]);
    assert_eq!(&frame[20*4..21*4], &[0;4]);
    let next=20*timing::SCANOUT_PITCH;
    assert_eq!(&frame[next..next+4], &[6,5,4,0]);
}

#[test]
fn frame_timestamp_retries_across_vblank_and_extends_wrapped_display_time() {
    struct Clock(std::vec::IntoIter<(u32,u32)>);
    impl intel_guc_upload::Bus for Clock {
        type Fault = ();
        fn read(&mut self, register:u32) -> Result<u32,()> {
            let (expected,value)=self.0.next().unwrap();
            assert_eq!(register,expected);
            Ok(value)
        }
        fn now_ns(&mut self)->u64 { 9_000_000_000_000 }
        fn write(&mut self,_:u32,_:u32)->Result<(),()> { unreachable!() }
        fn publish(&mut self) {}
        fn relax(&mut self) {}
    }
    let frame=0x70048;
    let counter=0x44070;
    let mut clock=Clock(vec![
        (frame,100),(counter,103),(frame,120),
        (frame,u32::MAX-1),(counter,3),(frame,u32::MAX-1),
    ].into_iter());
    assert_eq!(c10::frame_timestamp_ns(&mut clock),Ok(9_000_000_000_000-5000));
    assert!(clock.0.next().is_none());
}
