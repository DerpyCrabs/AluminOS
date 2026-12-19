#[path = "../../../kernel/src/intel/intel_display_timing.rs"]
mod intel_display_timing;
use intel_display_timing as timing;
use aluminos_display::edid::Timing;
use timing::{Error, Timings};

use crate::intel_guc_upload;
#[path = "../../../kernel/src/intel/intel_gmbus.rs"]
mod gmbus;
#[path = "../../../kernel/src/intel/intel_display_power.rs"]
mod intel_display_power;
use intel_display_power as power;
#[path = "../../../kernel/src/intel/intel_backlight.rs"]
mod intel_backlight;
#[path = "../../../kernel/src/intel/intel_dmc.rs"]
mod intel_dmc;
#[path = "../../../kernel/src/intel/intel_c10_bus.rs"]
mod intel_c10_bus;
use intel_c10_bus as c10;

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
    assert_eq!(Timings::new(monitor()).unwrap().registers(timing::Pipe::A), [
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
    let writes = Timings::new(m).unwrap().registers(timing::Pipe::A);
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
        assert_eq!(power.program_pipe(&mut bus, timing::Pipe::A, timings), Err(power::Error::Active));
        assert!(bus.writes.is_empty());
    }
    bus.regs.insert(0x70008, 0);
    power.program_pipe(&mut bus, timing::Pipe::A, timings).unwrap();
    assert_eq!(bus.writes, timings.registers(timing::Pipe::A));
    // Reprogram B while A continues scanning out.
    bus.writes.clear();
    bus.regs.insert(0x70008, 1 << 31);
    power.program_pipe(&mut bus, timing::Pipe::B, timings).unwrap();
    let pipe_b = timings.registers(timing::Pipe::A).map(|(r,v)| (r + 0x1000,v));
    assert_eq!(bus.writes, pipe_b);
    bus.regs.insert(0x71008, 1 << 30);
    bus.writes.clear();
    assert_eq!(power.program_pipe(&mut bus, timing::Pipe::B, timings), Err(power::Error::Active));
    assert!(bus.writes.is_empty());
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
    let mut phy=c10::Phy::new(&mut bus,&owner).unwrap();
    let writes=phy.idle_bus().wells.writes.len();
    assert_eq!(phy.flip_primary(requested,false),Err(c10::Error::Active));
    assert_eq!(phy.idle_bus().wells.writes.len(),writes);
    let state=phy.suspend();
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
fn cdclk_reconfiguration_preserves_an_active_transcoder() {
    let mut io=Wells::default();
    let power=power::Power::acquire(&mut io).unwrap();
    io.regs.insert(0x51004,2<<29);
    let clock=power::CoreClock::acquire(&mut io,&power).unwrap();
    io.regs.insert(0x73008,1<<30);
    io.writes.clear();
    assert_eq!(clock.configure_idle_pipe(&mut io,380_000_000),Err(power::Error::Active));
    assert!(io.writes.is_empty());
    io.regs.insert(0x73008,0);
    clock.configure_idle_pipe(&mut io,380_000_000).unwrap();
    assert_eq!(io.regs[&0x46008],0x8f00b6b6);
    assert_eq!(io.regs[&0x46000]&0x7ff,382);
    clock.restore(&mut io).unwrap();
    assert_eq!(io.regs[&0x46008],0);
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
fn linear_watermark_accounts_for_memory_frequency_transition_and_allocation() {
    let mode = Timing {
        pixel_clock_hz: 368_700_000, width: 2880, height: 1920,
        htotal: 3100, hsync_start: 2968, hsync_end: 3012,
        vtotal: 1982, vsync_start: 1924, vsync_end: 1929,
        hsync_positive: true, vsync_positive: true,
    };
    let timings = timing::Timings::new(mode).unwrap();
    assert_eq!(timings.linear_watermark(6, 2003), Some(0x80004018));
    assert_eq!(timings.linear_watermark(16, 54), Some(0x80008031));
    assert_eq!(timings.linear_watermark(16, 53), None);
    assert_eq!(timings.linear_watermark(0, 2003), None);
    assert_eq!(timings.tile4_watermark(6,182),Some(0x8001005c));
    assert_eq!(timings.tile4_watermark(6,181),None);
    assert_eq!(timings.tile4_watermark(40,273),Some(0x80014073));
    assert_eq!(timings.tile4_watermark(40,272),None);
}

#[test]
fn display_clock_covers_two_pixels_per_cycle_at_each_waveform_boundary() {
    for (hz, khz) in [(345_600_000,172_800),(345_600_001,192_000),(368_700_000,192_000),
                      (384_000_000,192_000),(384_000_001,307_200),(614_400_000,307_200)] {
        assert_eq!(power::CoreClock::waveform_for_pixel_clock(hz).unwrap().0,khz);
    }
    assert!(power::CoreClock::waveform_for_pixel_clock(614_400_001).is_none());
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
    let saved = power.stage_dbuf(&mut bus,false).unwrap();
    assert_eq!(bus.regs[&0x7027c],4050 << 16);
    assert_eq!(bus.regs[&0x45230],0x30);
    assert_eq!(bus.regs[&0x4438c],0xdc000000);
    power.retire_dbuf(&mut bus,saved).unwrap();
    assert_eq!(bus.regs[&0x7027c],0x30002);
    assert_eq!(bus.regs[&0x45230],0);
    assert_eq!(bus.regs[&0x45008],0);
    let dual = power.stage_dbuf(&mut bus,true).unwrap();
    assert_eq!(bus.regs[&0x4438c],0x1c000000);
    assert_eq!(bus.regs[&0x7027c],2002 << 16);
    power.retire_dbuf(&mut bus,dual).unwrap();
    assert_eq!(bus.regs[&0x7027c],0x30002);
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
    for (pipe,frame) in [(timing::Pipe::A,0x70048),(timing::Pipe::B,0x71048)] {
    let counter=0x44070;
    let mut clock=Clock(vec![
        (frame,100),(counter,103),(frame,120),
        (frame,u32::MAX-1),(counter,3),(frame,u32::MAX-1),
    ].into_iter());
    assert_eq!(c10::frame_timestamp_ns(&mut clock,pipe),Ok(9_000_000_000_000-5000));
    assert!(clock.0.next().is_none());
    }
}

#[path = "../../../kernel/src/intel/intel_dp_aux.rs"]
mod dp_aux;

#[test]
fn type_c_aux_uses_firmware_routing_and_preserves_reply_length() {
    struct Aux {
        writes: Vec<(u32,u32)>,
        regs: std::collections::BTreeMap<u32,u32>,
        commands: usize,
        now: u64,
    }
    impl intel_guc_upload::Bus for Aux {
        type Fault = ();
        fn read(&mut self, reg:u32) -> Result<u32,()> {
            if matches!(reg,0x70040|0x71040) && self.regs.get(&(reg-0x38)) == Some(&0xc0000000) {
                *self.regs.entry(reg).or_default() += 1;
                *self.regs.entry(reg+8).or_default() += 8334;
            }
            Ok(*self.regs.get(&reg).unwrap_or(&0))
        }
        fn write(&mut self, reg:u32, value:u32) -> Result<(),()> {
            self.writes.push((reg,value));
            // TC1 is connected but the board routes its AUX to channel G.
            let ctl = 0x16f410;
            if reg == ctl && value & (1 << 31) != 0 {
                let request = self.regs[&(ctl+4)];
                let (len, first) = match request {
                    0x9000000f => {
                        assert_eq!((value >> 20) & 31, 4);
                        self.commands += 1;
                        (17, 0x001214c4)
                    }
                    0x90020205 => (7, 0x00777701),
                    0x90021007 => {
                        self.regs.insert(ctl+8, 0x000180ff);
                        self.regs.insert(ctl+12, 0xff000000);
                        (9,0x00018000)
                    }
                    0x40005000 | 0x10005000 => (1,0),
                    0x5000500f => {
                        for i in 2..6 {self.regs.insert(ctl+4*i,0);}
                        (17,0)
                    }
                    0x80010701 => {assert_eq!(self.regs[&(ctl+8)] >> 16,1); (1,0)},
                    0x80060000 | 0x80010001 | 0x80010200 | 0x80010303 => (1, 0),
                    _ => panic!("unexpected DPCD request {request:#x}"),
                };
                self.regs.insert(ctl, (1 << 30) | (len << 20) | (1 << 19));
                self.regs.insert(ctl+4, first);
            } else if matches!(reg,0x7019c|0x7119c) {
                self.regs.insert(reg,value);
                self.regs.insert(reg+0x10,value);
            } else if matches!(reg,0x70008|0x71008) {
                self.regs.insert(reg, value | ((value >> 1) & (1 << 30)));
                if value >> 31 == 0 { self.regs.insert(reg, value & !(1 << 30)); }
            } else if reg == 0x45404 {
                let requests = (1 << 13) | (1 << 3);
                self.regs.insert(reg,(value & !(requests >> 1)) | ((value & requests) >> 1));
            } else if reg == 0x16f200 {
                self.regs.insert(reg,(value & !(1<<28)) | ((value & (1<<29)) >> 1));
            } else if reg == 0x64300 {
                self.regs.insert(reg,value);
                let base = self.regs.entry(0x16f200).or_default();
                if value >> 31 == 1 { *base &= !(1<<7); } else { *base |= 1<<7; }
            } else if reg == 0x16f204 {
                self.regs.insert(reg, (value & !0x33000000) | ((value & 0xc0000000) >> 2));
            } else if reg == 0x16f260 {
                self.regs.insert(reg, (value & !0x55000000) | ((value & 0xaa000000) >> 1));
            } else if matches!(reg, 0x16f240 | 0x16f244) {
                self.regs.insert(reg, 0);
                if value & (1 << 31) != 0 {
                    let reply = match (value >> 27) & 15 { 3 => 4, 2 => 5, 1 => 0, _ => unreachable!() };
                    self.regs.insert(reg + 8, (1 << 31) | (reply << 27));
                }
            } else {
                self.regs.insert(reg,value);
            }
            Ok(())
        }
        fn now_ns(&mut self) -> u64 { self.now += 1000; self.now }
        fn relax(&mut self) {}
        fn publish(&mut self) {}
    }
    let port=dp_aux::Port::from_vbt(13,0x70,false).unwrap();
    assert!(dp_aux::Port::from_vbt(13,0,false).is_none());
    assert!(dp_aux::Port::from_vbt(1,0x60,false).is_none());
    let mut bus=Aux { writes: Vec::new(), regs: [(0x16fe50,1<<16),(0x161500,4),(0x16f200,1<<4),(0x163880,3)].into(),
                      commands:0,now:0 };
    let caps=port.with_sink(&mut bus, |_, connection| Ok(connection.caps)).unwrap().unwrap();
    assert_eq!(&caps[..3], &[0x12,0x14,0xc4]);
    assert_eq!(bus.commands,1);
    assert_eq!(bus.regs[&0x16f200],1<<4);
    assert_eq!(bus.regs[&0x16f410] & (1<<19),0);
    let caps = port.with_sink(&mut bus, |bus,_| {
        port.exchange(bus,&[1;21],&mut [0;1])
    });
    assert_eq!(caps,Err(dp_aux::Error::Size));
    assert_eq!(bus.regs[&0x16f200],1<<4);
    assert_eq!(bus.regs[&0x16f410] & (1<<19),0);
    let mut connection = port.connect(&mut bus).unwrap().unwrap();
    assert_eq!(bus.regs[&0x16f200] & 0x60, 0x60);
    assert_ne!(bus.regs[&0x16f410] & (1 << 19), 0);
    assert_eq!(connection.pipe(),None);
    assert!(!connection.stream_running());
    assert!(connection.symbol_errors(&mut bus).is_err());
    assert_eq!(port.edid_block(&mut bus,16),Err(dp_aux::Error::Size));
    assert_eq!(port.edid_block(&mut bus,0),Ok([0;128]));
    let plan = timing::DpMode::new(monitor(),connection.link().unwrap()).unwrap();
    assert_eq!(connection.prepare_stream(&mut bus,timing::Pipe::B,&plan),Err(dp_aux::Error::Unavailable));
    assert!(!bus.regs.contains_key(&0x46144));
    bus.regs.insert(0x16f260,0xf0008400);
    bus.regs.insert(0x71008,1<<30);
    assert_eq!(connection.prepare_stream(&mut bus,timing::Pipe::B,&plan),Err(dp_aux::Error::Busy));
    bus.regs.insert(0x71008,0);
    connection.prepare_stream(&mut bus,timing::Pipe::B,&plan).unwrap();
    assert_eq!(bus.regs[&0x46144],0x60000000);
    assert_eq!(bus.regs[&0x61400] & 0xff000007,0x22000006);
    assert_eq!(bus.regs[&0x61410],0x21);
    assert_eq!(bus.regs[&0x61030],plan.stream_m_n[0]);
    assert!(!bus.regs.contains_key(&0x60400));
    // Reject an inherited live clock without taking ownership. Start only
    // after the pipe and port are quiescent, then retain until PLL shutdown.
    assert!(connection.start_clock(&mut bus).is_err());
    bus.regs.insert(0x16f260,0);
    bus.regs.insert(0x46070,3<<30);
    let ready = bus.regs[&0x16f200] | (1 << 24);
    bus.regs.insert(0x16f200,ready);
    connection.start_clock(&mut bus).unwrap();
    assert_eq!(bus.regs[&0x64330],540000);
    assert_eq!(bus.regs[&0x16f260] & 0xff000000,0xf0000000);
    assert_eq!(connection.release(&mut bus),Err(dp_aux::Error::Busy));
    connection.stop_clock(&mut bus).unwrap();
    assert_eq!(bus.regs[&0x16f260] & 0xff000000,0);
    bus.regs.insert(0x46144,0);
    bus.regs.insert(0x42000,(1<<25)|(1<<20));
    connection.train_stream(&mut bus,timing::Pipe::B,&plan).unwrap();
    assert_eq!(bus.regs[&0x61540],0x80040300);
    assert_eq!(bus.regs[&0x64300] >> 31,1);
    assert_eq!(connection.start_stream(&mut bus).unwrap(),8334);
    assert_eq!(connection.pipe(),Some(timing::Pipe::B));
    assert!(connection.stream_running());
    assert_eq!(connection.symbol_errors(&mut bus).unwrap(),[Some(1),None,Some(1),Some(32767)]);
    assert_eq!(bus.regs[&0x71008],3<<30);
    assert!(connection.present_linear(&mut bus,&plan,4097).is_err());
    let timestamp=bus.regs[&0x71048];
    bus.regs.insert(0x44070,timestamp);
    bus.regs.insert(0x45780,0);
    bus.regs.insert(0x4578c,10);
    for surface in [0x1000000,0x2000000] {
        connection.present_linear(&mut bus,&plan,surface).unwrap();
        assert_eq!(bus.regs[&0x711ac],surface);
        assert!(bus.regs[&0x71258]>bus.regs[&0x71240]);
        assert_ne!(bus.regs[&0x71180] >> 31,0);
        assert!(!bus.regs.contains_key(&0x7019c));
    }
    let tiled_pitch=plan.pitch.next_multiple_of(128);
    let linear_control=bus.regs[&0x71180];
    let linear_watermark=bus.regs[&0x71240];
    let tile=c10::PlaneLayout::Tile4;
    connection.arm_surface(&mut bus,&plan,0x3000000,tile,tiled_pitch,true).unwrap();
    assert_eq!(bus.regs[&0x71180],tile.registers(tiled_pitch,false).unwrap().0);
    assert_eq!(bus.regs[&0x71240],plan.timings.tile4_watermark(6,2003).unwrap());
    connection.arm_surface(&mut bus,&plan,0x4000000,tile,tiled_pitch,true).unwrap();
    assert_eq!(bus.regs[&0x71180],tile.registers(tiled_pitch,true).unwrap().0);
    bus.writes.clear();
    connection.arm_surface(&mut bus,&plan,0x5000000,tile,tiled_pitch,true).unwrap();
    assert_eq!(bus.writes, [(0x71180,tile.registers(tiled_pitch,true).unwrap().0),(0x7119c,0x5000000)]);
    // Hardware-scaled 1280x720 Tile4 RGBX surface on 1920x1280 DP Pipe B (letterboxed to 1920x1080 at y=100).
    let scaled_surface = c10::PlaneSurface { width: 1280, height: 720, rgbx: true };
    let scaled_pitch = 1280 * 4;
    connection.arm_surface_scaled(&mut bus,&plan,0x6000000,tile,scaled_pitch,scaled_surface,true,&aluminos_scene::DamageRegion::Full).unwrap();
    assert_eq!(bus.regs[&0x68980], 0x8200_0000);
    assert_eq!(bus.regs[&0x68970], 100);
    assert_eq!(bus.regs[&0x68974], (1920 << 16) | 1080);
    assert_eq!(bus.regs[&0x68988], c10::scaler_phase(720, 1080));
    assert_eq!(bus.regs[&0x68994], c10::scaler_phase(1280, 1920));
    assert_eq!(bus.regs[&0x7102c], 0x50 << 24);
    assert_eq!(bus.regs[&0x7127c], ((2048 + 2003 - 1) << 16) | 2048);
    assert_eq!(bus.regs[&0x7118c], 0);
    assert_eq!(bus.regs[&0x71190], ((720 - 1) << 16) | (1280 - 1));
    assert_eq!(bus.regs[&0x71180], tile.registers_with_order(scaled_pitch, false, true).unwrap().0);
    // Steady-state scaled flip touches only PLANE_SURF (sync flip enforced, no scaler churn).
    bus.writes.clear();
    connection.arm_surface_scaled(&mut bus,&plan,0x7000000,tile,scaled_pitch,scaled_surface,true,&aluminos_scene::DamageRegion::Full).unwrap();
    assert_eq!(bus.writes, [(0x7119c, 0x7000000)]);
    // A standalone game has no desktop buffer to restore. Retire its plane
    // before unmapping the image, then reuse the link for a new swapchain.
    connection.retire_plane(&mut bus).unwrap();
    let timestamp=bus.regs[&0x71048];
    bus.regs.insert(0x44070,timestamp);
    assert_eq!(bus.regs[&0x71180], 0);
    assert_eq!(bus.regs[&0x7119c], 0);
    assert_eq!(bus.regs[&0x68980], 0);
    assert_eq!(connection.pipe(), Some(timing::Pipe::B));
    connection.arm_surface_scaled(&mut bus,&plan,0x7000000,tile,scaled_pitch,scaled_surface,true,&aluminos_scene::DamageRegion::Full).unwrap();
    assert_ne!(bus.regs[&0x68980], 0);
    // Returning to native desktop scanout detaches Pipe B Scaler 1 and restores native plane geometry.
    connection.present_linear(&mut bus,&plan,0x2000000).unwrap();
    assert_eq!(bus.regs[&0x68980], 0);
    assert_eq!(bus.regs[&0x68970], 0);
    assert_eq!(bus.regs[&0x68974], 0);
    assert_eq!(bus.regs[&0x7102c], 0x14 << 24);
    assert_eq!(bus.regs[&0x71190], ((plan.mode.height - 1) << 16) | (plan.mode.width - 1));
    assert_eq!(bus.regs[&0x71180],linear_control);
    assert_eq!(bus.regs[&0x71240],linear_watermark);
    assert!(!bus.regs.contains_key(&0x7019c));
    // A submitted surface cannot retire until the hardware live address changes.
    bus.regs.insert(0x701ac,0x2000000); // A different pipe already latched the same address.
    bus.regs.insert(0x711ac,0x1000000);
    assert_eq!(dp_aux::Connection::poll_linear(&mut bus,timing::Pipe::B,0x2000000).unwrap(),None);
    bus.regs.insert(0x711ac,0x2000000);
    assert!(dp_aux::Connection::poll_linear(&mut bus,timing::Pipe::B,0x2000000).unwrap().is_some());
    let mut timing=plan.mode;
    timing.pixel_clock_hz /= 2;
    let slower=timing::DpMode::new(timing,connection.link().unwrap()).unwrap();
    let mut invalid=slower;
    invalid.stream_m_n[0] ^= 1;
    assert!(connection.retime_stream(&mut bus,&invalid).is_err());
    assert_eq!(bus.regs[&0x711ac],0x2000000);
    assert_ne!(bus.regs[&0x71180] >> 31,0);
    connection.retime_stream(&mut bus,&slower).unwrap();
    assert_eq!(bus.regs[&0x61030],slower.stream_m_n[0]);
    assert_eq!(bus.regs[&0x64300] >> 31,1);
    assert_eq!(bus.regs[&0x71180],0);
    connection.stop_transport(&mut bus).unwrap();
    assert_eq!(bus.regs[&0x711ac],0);
    assert_eq!(bus.regs[&0x71180],0);
    for reg in [0x46144,0x45404] { assert_eq!(bus.regs[&reg],0); }
    connection.train_stream(&mut bus,timing::Pipe::A,&plan).unwrap();
    connection.start_stream(&mut bus).unwrap();
    let timestamp=bus.regs[&0x70048];
    bus.regs.insert(0x44070,timestamp);
    connection.present_linear(&mut bus,&plan,0x3000000).unwrap();
    assert_eq!(bus.regs[&0x701ac],0x3000000);
    assert_eq!(bus.regs[&0x711ac],0);
    connection.stop_transport(&mut bus).unwrap();
    assert_eq!(bus.regs[&0x701ac],0);
    bus.regs.insert(0x16f200,ready & !(1 << 24));
    let ctl = bus.regs[&0x16f410];
    bus.regs.insert(0x16f410, ctl | (1 << 31));
    assert_eq!(connection.release(&mut bus), Err(dp_aux::Error::Busy));
    assert_eq!(bus.regs[&0x16f200] & 0x60, 0x60);
    bus.regs.insert(0x16f410, ctl);
    connection.release(&mut bus).unwrap();
    assert_eq!(bus.regs[&0x16f200], 1 << 4);
    assert_eq!(bus.regs[&0x16f410] & (1 << 19), 0);
    bus.regs.insert(0x163880, 4);
    let link = port.with_sink(&mut bus, |_, c| Ok(c.link().unwrap())).unwrap().unwrap();
    assert_eq!(link, aluminos_display::displayport::Link::from_dpcd(0x14, 2).unwrap());
    bus.regs.insert(0x163880, 0);
    assert_eq!(port.with_sink(&mut bus, |_,_| Ok(())), Err(dp_aux::Error::Unavailable));
    assert_eq!(bus.regs[&0x16f200], 1 << 4);
    bus.regs.insert(0x16fe50,0);
    assert_eq!(port.with_sink(&mut bus, |_, connection| Ok(connection.caps)),Ok(None));
    assert_eq!(bus.commands,4);
    // Fixed DP wiring uses PCH hotplug even with no DP-alt pin assignment.
    let fixed=dp_aux::Port::from_vbt(13,0x70,true).unwrap();
    bus.regs.insert(0xc4000,1<<24);
    bus.regs.insert(0xc4034,0x8030);
    let fixed_link=fixed.with_sink(&mut bus,|_,c|Ok(c.link().unwrap())).unwrap().unwrap();
    assert_eq!(bus.regs[&0xc4034],0x8008);
    assert_eq!(fixed_link,aluminos_display::displayport::Link::from_dpcd(0x14,4).unwrap());
    bus.regs.insert(0xc4000,0);
    bus.regs.insert(0x16fe50,1<<16);
    bus.regs.insert(0x163880,4);
    let alt_link=fixed.with_sink(&mut bus,|_,c|Ok(c.link().unwrap())).unwrap().unwrap();
    assert_eq!(alt_link,aluminos_display::displayport::Link::from_dpcd(0x14,2).unwrap());
}

#[path = "../../../kernel/src/intel/intel_c20.rs"]
mod intel_c20;

#[test]
fn dp_pll_stages_only_the_inactive_bank_and_stops_on_io_failure() {
    for (active_b, tx, pll) in [(false,0xcf2a,0xcb4e),(true,0xcf2e,0xcb5a)] {
        let mut words = Vec::new();
        intel_c20::stage_dp_pll(0x14,active_b,|a,v| { words.push((a,v)); Ok::<(),()>(()) }).unwrap();
        assert_eq!(words.len(),18);
        assert_eq!(words[0],(tx,0xbe88));
        assert_eq!(words[7],(pll,0x108c));
        assert_eq!(words[17],(pll-10,0));
    }
    let mut attempts = 0;
    assert_eq!(intel_c20::stage_dp_pll(0x14,false,|_,_| { attempts+=1; Err(7) }),Err(intel_c20::Error::Write(7)));
    assert_eq!(attempts,1);
    assert_eq!(intel_c20::stage_dp_pll::<()>(0xff,false,|_,_| unreachable!()),Err(intel_c20::Error::Rate));
}

#[test]
fn dp_mode_selects_refresh_within_link_and_sizes_each_surface() {
    let slow = monitor();
    let fast = Timing { pixel_clock_hz: slow.pixel_clock_hz * 2, ..slow };
    let other = Timing { width: 1280, ..fast };
    let link = aluminos_display::displayport::Link::from_dpcd(0x14, 4).unwrap();
    let plans = timing::dp_modes([other, slow, fast, fast], Some(slow), link, None);
    assert_eq!(plans.iter().map(|p| p.mode).collect::<Vec<_>>(), [fast, slow, other]);
    assert_eq!(plans[2].pitch, 1280 * 4);
    assert_eq!(plans[2].bytes, 1280 * 4 * other.height as usize);
    let faster = Timing { pixel_clock_hz: fast.pixel_clock_hz + 25_000_000, ..fast };
    assert_eq!(timing::dp_modes([faster,fast,slow], Some(slow), link, Some(120_000))[0].mode,fast);
    let narrow = aluminos_display::displayport::Link::from_dpcd(0x14, 1).unwrap();
    assert_eq!(timing::dp_modes([fast, slow], Some(fast), narrow, None)[0].mode, slow);
}

#[test]
fn c20_applies_sink_request_to_all_transmitters_before_override_enable() {
    let mut io = messages();
    let mut bus = c10::MessageBus::new(&mut io, 0x64140);
    assert_eq!(intel_c20::set_four_lane_levels(&mut bus, 2, 2), Err(c10::Error::Address));
    intel_c20::set_four_lane_levels(&mut bus, 2, 1).unwrap();
    let writes: Vec<_> = io.wells.writes.iter().filter(|(reg,v)|
        matches!(*reg,0x64140|0x64144) && (v >> 27) & 15 == 2)
        .map(|(reg,v)| (*reg, v & 0xfff, (v >> 16) & 0xff)).collect();
    assert_eq!(writes.len(), 14);
    for (i, chunk) in writes[..12].chunks_exact(3).enumerate() {
        let lane = i / 2;
        let base = 0xd80 + ((lane ^ (i % 2)) as u32 * 16);
        let reg = 0x64140 + lane as u32 * 4;
        assert_eq!(chunk, [(reg,base,0x40),(reg,base+1,0x40|40),(reg,base+2,0x40|6)]);
    }
    assert_eq!(&writes[12..], [(0x64140,0xd71,0x5f),(0x64144,0xd71,0x5f)]);
}

#[test]
fn pipe_candidates_respect_individual_hardware_disable_bits() {
    use timing::Pipe;
    assert_eq!(Pipe::available(0).map(Pipe::index).collect::<Vec<_>>(),[0,1]);
    assert_eq!(Pipe::available(0).collect::<Vec<_>>(),[Pipe::A,Pipe::B]);
    assert_eq!(Pipe::available(1<<30).collect::<Vec<_>>(),[Pipe::B]);
    assert_eq!(Pipe::available(1<<21).collect::<Vec<_>>(),[Pipe::A]);
    assert_eq!(Pipe::available(u32::MAX).count(),0);
}

#[test]
fn psr2_selective_update_aligns_scanlines_and_preserves_clean_and_full() {
    use aluminos_scene::{DamageRect, DamageRegion};
    assert_eq!(dp_aux::Psr2SelectiveUpdate::from_damage(DamageRegion::Clean, 2880, 1920), None);
    let full = dp_aux::Psr2SelectiveUpdate::from_damage(DamageRegion::Full, 2880, 1920).unwrap();
    assert!(full.full_frame);
    assert_eq!((full.su_y_start, full.su_y_end), (0, 1920));
    let mut partial = DamageRegion::Clean;
    partial.include_rect(DamageRect::new(100, 13, 40, 10));
    let su = dp_aux::Psr2SelectiveUpdate::from_damage(partial, 2880, 1920).unwrap();
    assert!(!su.full_frame);
    assert_eq!((su.su_y_start, su.su_y_end), (12, 24));
    assert_eq!(su.plane_rect, DamageRect::new(100, 12, 40, 12));
}

#[test]
fn panther_lake_lp_watermarks_enable_all_six_levels() {
    // ThinkPad X1 Carbon Gen 14 2880x1800@120Hz EDID timing and live MEM_LATENCY registers.
    let mode = aluminos_display::edid::Timing {
        width: 2880,
        height: 1800,
        htotal: 3080,
        hsync_start: 2888,
        hsync_end: 2920,
        vtotal: 1920,
        vsync_start: 1880,
        vsync_end: 1896,
        pixel_clock_hz: 709_633_000,
        hsync_positive: true,
        vsync_positive: false,
    };
    let timings = timing::Timings::new(mode).unwrap();
    let dp_mode = timing::DpMode {
        mode,
        timings,
        pitch: 2880 * 4,
        bytes: 2880 * 1800 * 4,
        stream_m_n: [0; 4],
    };
    let wm = dp_aux::compute_lp_watermarks(
        0x0062_0000, // LP0=0 (+6=6us), LP1=98us (+6=104us)
        0x0087_0073, // LP2=115us (+6=121us), LP3=135us (+6=141us)
        0x0087_0087, // LP4=135us (+6=141us), LP5=135us (+6=141us)
        0x0000_000c, // SAGV block_time=12us
        &dp_mode,
        c10::PlaneLayout::Tile4,
        2003,
    )
    .expect("Panther Lake WM0..WM5 must fit within 2003-block DDB");
    for level in 0..6 {
        assert_ne!(wm.levels[level] >> 31, 0, "WM{level} must be enabled");
        if level > 0 {
            assert!((wm.levels[level] & 0x1fff) >= (wm.levels[level - 1] & 0x1fff));
        }
    }
    assert_ne!(wm.sagv >> 31, 0);
    assert_ne!(wm.trans >> 31, 0);
}

#[test]
fn plane_scaler_aspect_fit_and_rgbx_plane_ctl() {
    use c10::{
        PlaneLayout, ScalerPlan, ScalerRect, aspect_fit, configure_pipe_chicken, scaler_phase,
        write_pipe_misc2_bubble, write_plane_scaler,
    };
    assert_eq!(aspect_fit(2880, 1920, 2880, 1920), Some(ScalerPlan::Native));
    assert_eq!(
        aspect_fit(1280, 720, 2880, 1920),
        Some(ScalerPlan::Scaled(ScalerRect { x: 0, y: 150, width: 2880, height: 1620 }))
    );
    assert_eq!(
        aspect_fit(1024, 768, 2880, 1920),
        Some(ScalerPlan::Scaled(ScalerRect { x: 160, y: 0, width: 2560, height: 1920 }))
    );
    assert_eq!(aspect_fit(3840, 2160, 2880, 1920), None);
    assert_eq!(aspect_fit(4, 4, 2880, 1920), None);
    assert_eq!(scaler_phase(1280, 2880), 0x2e38);
    assert_eq!(scaler_phase(720, 1620), 0x2e38);
    let bgrx = PlaneLayout::Tile4.registers_with_order(5120, false, false).unwrap();
    let rgbx = PlaneLayout::Tile4.registers_with_order(5120, false, true).unwrap();
    assert_eq!(bgrx.1, 40);
    assert_eq!(rgbx.1, 40);
    assert_eq!(rgbx.0 ^ bgrx.0, 1 << 20);
    let mut bus = messages();
    configure_pipe_chicken(&mut bus, timing::Pipe::A).unwrap();
    assert_eq!(bus.wells.regs[&0x70038], (1 << 30) | (1 << 15) | (1 << 7));
    configure_pipe_chicken(&mut bus, timing::Pipe::B).unwrap();
    assert_eq!(bus.wells.regs[&0x71038], (1 << 30) | (1 << 15) | (1 << 7));
    write_pipe_misc2_bubble(&mut bus, timing::Pipe::A, false).unwrap();
    assert_eq!(bus.wells.regs[&0x7002c], 0x14 << 24);
    let rect = ScalerRect { x: 0, y: 150, width: 2880, height: 1620 };
    write_plane_scaler(&mut bus, timing::Pipe::A, Some((1280, 720)), Some(rect)).unwrap();
    assert_eq!(bus.wells.regs[&0x7002c], 0x50 << 24);
    assert_eq!(bus.wells.regs[&0x68180], 0x8200_0000);
    assert_eq!(bus.wells.regs[&0x68188], 0x2e38);
    assert_eq!(bus.wells.regs[&0x68194], 0x2e38);
    assert_eq!(bus.wells.regs[&0x68170], 150);
    assert_eq!(bus.wells.regs[&0x68174], (2880 << 16) | 1620);
    write_plane_scaler(&mut bus, timing::Pipe::B, Some((1280, 720)), Some(rect)).unwrap();
    assert_eq!(bus.wells.regs[&0x7102c], 0x50 << 24);
    assert_eq!(bus.wells.regs[&0x68980], 0x8200_0000);
    assert_eq!(bus.wells.regs[&0x68988], 0x2e38);
    assert_eq!(bus.wells.regs[&0x68994], 0x2e38);
    assert_eq!(bus.wells.regs[&0x68970], 150);
    assert_eq!(bus.wells.regs[&0x68974], (2880 << 16) | 1620);
    write_plane_scaler(&mut bus, timing::Pipe::A, None, None).unwrap();
    assert_eq!(bus.wells.regs[&0x7002c], 0x14 << 24);
    assert_eq!(bus.wells.regs[&0x68180], 0);
    assert_eq!(bus.wells.regs[&0x68174], 0);
}

#[test]
fn display30_edp_a_cdclk_c10_train_and_oled_5nit_contract() {
    struct EdpBus {
        regs: std::collections::BTreeMap<u32, u32>,
        dpcd: std::collections::BTreeMap<u32, u8>,
        c10_writes: Vec<(u8, u16, u8)>,
        link_m1_relatched_after_normal: bool,
        blc_enabled_before_stream: bool,
        now: u64,
    }
    impl intel_guc_upload::Bus for EdpBus {
        type Fault = ();
        fn read(&mut self, reg: u32) -> Result<u32, ()> {
            if reg == 0x70040 && self.regs.get(&0x70008) == Some(&0xc000_0000) {
                *self.regs.entry(0x70040).or_default() += 1;
                *self.regs.entry(0x70048).or_default() += 8334;
            }
            Ok(*self.regs.get(&reg).unwrap_or(&0))
        }
        fn write(&mut self, reg: u32, value: u32) -> Result<(), ()> {
            match reg {
                0x46070 => {
                    let mut next = value;
                    if value & (1 << 31) != 0 {
                        next |= 1 << 30;
                    } else {
                        next &= !(1 << 30);
                    }
                    if value & (1 << 23) != 0 {
                        next |= 1 << 22;
                    } else {
                        next &= !(1 << 22);
                    }
                    self.regs.insert(reg, next);
                }
                0xc7204 => {
                    if value & (1 << 2) != 0 && self.regs.get(&0x70008).copied().unwrap_or(0) & (1 << 30) == 0 {
                        self.blc_enabled_before_stream = true;
                    }
                    self.regs.insert(reg, value);
                    let status = if value & 1 != 0 { 0x8000_0008 } else { 0 };
                    self.regs.insert(0xc7200, status);
                }
                0x16fa10 if value & (1 << 31) != 0 => {
                    let word0 = self.regs.get(&0x16fa14).copied().unwrap_or(0).to_be_bytes();
                    let cmd = word0[0] & 0xf0;
                    let addr = ((u32::from(word0[0] & 0x0f)) << 16)
                        | (u32::from(word0[1]) << 8)
                        | u32::from(word0[2]);
                    let count = usize::from(word0[3]) + 1;
                    let mut reply = [0u8; 20];
                    let reply_len = if cmd == 0x90 {
                        reply[0] = 0;
                        for i in 0..count {
                            reply[1 + i] = *self.dpcd.get(&(addr + i as u32)).unwrap_or(&0);
                        }
                        1 + count
                    } else if cmd == 0x80 {
                        let mut payload = [0u8; 16];
                        for w in 0..4 {
                            let bytes = self.regs.get(&(0x16fa18 + w as u32 * 4)).copied().unwrap_or(0).to_be_bytes();
                            payload[w * 4..w * 4 + 4].copy_from_slice(&bytes);
                        }
                        for i in 0..count {
                            self.dpcd.insert(addr + i as u32, payload[i]);
                        }
                        reply[0] = 0;
                        1
                    } else {
                        reply[0] = 0;
                        1
                    };
                    for (i, chunk) in reply[..reply_len].chunks(4).enumerate() {
                        let mut w = [0u8; 4];
                        w[..chunk.len()].copy_from_slice(chunk);
                        self.regs.insert(0x16fa14 + i as u32 * 4, u32::from_be_bytes(w));
                    }
                    self.regs.insert(0x16fa10, (1 << 30) | ((reply_len as u32) << 20) | (1 << 19));
                }
                0x64000 => {
                    let mut next = value;
                    if value & (1 << 29) != 0 { next |= 1 << 28; } else { next &= !(1 << 28); }
                    self.regs.insert(reg, next);
                    let base = self.regs.entry(0x16fa00).or_default();
                    if value >> 31 == 1 { *base &= !(1 << 7); } else { *base |= 1 << 7; }
                }
                0x16fa04 => {
                    self.regs.insert(reg, (value & !0x3300_0000) | ((value & 0xc000_0000) >> 2));
                }
                0x16fa60 => {
                    self.regs.insert(reg, (value & !0x5500_0000) | ((value & 0xaa00_0000) >> 1));
                }
                0x16fa40 | 0x16fa44 => {
                    self.regs.insert(reg, 0);
                    if value & (1 << 31) != 0 {
                        let lane = u8::from(reg == 0x16fa44);
                        let cmd = (value >> 27) & 0xf;
                        let addr = (value & 0xfff) as u16;
                        let data = ((value >> 16) & 0xff) as u8;
                        if cmd == 1 || cmd == 2 {
                            self.c10_writes.push((lane, addr, data));
                        }
                        let reply = match cmd { 3 => 4, 2 => 5, 1 => 0, _ => 0 };
                        self.regs.insert(reg + 8, (1 << 31) | (reply << 27));
                    }
                }
                0x7019c => {
                    self.regs.insert(reg, value);
                    self.regs.insert(0x701ac, value);
                }
                0x70008 => {
                    let next = if value >> 31 != 0 { value | (1 << 30) } else { value & !(1 << 30) };
                    self.regs.insert(reg, next);
                }
                0x60040 => {
                    if self.regs.get(&0x60540).copied().unwrap_or(0) & ((1 << 31) | (7 << 8))
                        == ((1 << 31) | (3 << 8))
                    {
                        self.link_m1_relatched_after_normal = true;
                    }
                    self.regs.insert(reg, value);
                }
                0x45234 => {
                    self.regs.insert(reg, value & !(1 << 31));
                }
                0x45404 => {
                    let req = (1 << 1) | (1 << 11);
                    self.regs.insert(reg, (value & !(req >> 1)) | ((value & req) >> 1));
                }
                _ => {
                    self.regs.insert(reg, value);
                }
            }
            Ok(())
        }
        fn now_ns(&mut self) -> u64 { self.now += 1000; self.now }
        fn relax(&mut self) {}
        fn publish(&mut self) {}
    }

    let mut bus = EdpBus {
        regs: [
            (0x42000, (1 << 27) | (1 << 26) | (1 << 21)),
            (0x51004, 2 << 29),
            (0x46070, 0x13),
            (0x16fa00, (1 << 24) | (1 << 7)),
            (0xc7204, 0x70),
        ].into(),
        dpcd: [
            (0x000, 0x14), (0x001, 0x1e), (0x002, 0xc4),
            (0x0b0, 0x07), (0x0b1, 0x20),
            (0x202, 0x77), (0x203, 0x77), (0x204, 0x01),
            (0x700, 0x06), (0x701, 0x9b), (0x702, 0x86), (0x703, 0xf4),
        ].into(),
        c10_writes: Vec::new(),
        link_m1_relatched_after_normal: false,
        blc_enabled_before_stream: false,
        now: 0,
    };

    let pw = power::Power::acquire(&mut bus).unwrap();
    let clock = power::CoreClock::acquire_for(&mut bus, &pw, true).unwrap();
    assert_eq!(bus.regs[&0x46000], 1 << 25);
    assert_eq!(bus.regs[&0x46070] & 0xff, 16);
    // ThinkPad 2880x1800 @ 120Hz (709.633 MHz) crawls CDCLK PLL to ratio 19 (364.8 MHz).
    clock.configure_idle_pipe(&mut bus, 709_633_000).unwrap();
    assert_eq!(bus.regs[&0x46070] & 0xff, 19);
    assert_eq!(bus.regs[&0x46008], 0x8f00_ffff);
    assert_eq!(bus.regs[&0x46000], 1 << 25);

    let port = dp_aux::Port::from_vbt_for(10, 0x40, false, true)
        .unwrap()
        .with_lane_reversal(true);
    let mut conn = port.connect(&mut bus).unwrap().unwrap();
    assert!(!bus.blc_enabled_before_stream);
    assert_eq!(bus.regs[&0xc7204] & (1 << 2), 0);
    // OLED luminance clamped to 5000 millinits (0x001388) immediately on connect.
    assert_eq!([bus.dpcd[&0x734], bus.dpcd[&0x735], bus.dpcd[&0x736]], [0x88, 0x13, 0x00]);

    let link = conn.link().unwrap();
    let mode = Timing {
        pixel_clock_hz: 709_633_000, width: 2880, height: 1800,
        htotal: 3080, hsync_start: 2888, hsync_end: 2920,
        vtotal: 1920, vsync_start: 1880, vsync_end: 1896,
        hsync_positive: true, vsync_positive: false,
    };
    let dp_mode = timing::DpMode::new(mode, link).unwrap();
    conn.train_stream(&mut bus, timing::Pipe::A, &dp_mode).unwrap();
    assert_eq!(bus.regs[&0x46140], 1 << 28);
    assert_eq!(bus.regs[&0x60400] & (0xf << 27), 1 << 27);
    // Lane-reversed ThinkPad eDP-1: PORT_REVERSAL in both PORT_BUF_CTL1 and DDI_BUF_CTL,
    // LANE1_PHY_CLOCK_SELECT + Lane 1 PLL/REFCLK in PORT_CLOCK_CTL, non-SSC C10 PLL.
    assert_eq!(bus.regs[&0x16fa00] & ((1 << 16) | 14), (1 << 16) | 6);
    assert_eq!(bus.regs[&0x16fa60] & 0xff00_8500, 0x0f00_8500);
    assert_eq!(bus.regs[&0x64000] & ((1 << 31) | (1 << 29) | (1 << 28) | (1 << 16) | 14),
        (1 << 31) | (1 << 29) | (1 << 28) | (1 << 16) | 6);
    // Display 30 fixed-RR VRR timing generator programmed before stream start.
    assert_eq!(bus.regs[&0x60434], 0x77f);
    assert_eq!(bus.regs[&0x60424], 0x77f);
    assert_eq!(bus.regs[&0x60438], 0x77f);
    assert_eq!(bus.regs[&0x60078], 0x0018_0028);
    assert_eq!(bus.regs[&0x60204], 0x0000_0028);
    assert!(bus.c10_writes.iter().any(|&(l, a, v)| l == 0 && a == 0xc00 && v == 0x34));
    assert!(bus.c10_writes.iter().any(|&(l, a, v)| l == 0 && a == 0xc04 && v == 0x00));
    assert!(bus.c10_writes.iter().any(|&(l, a, v)| l == 0 && a == 0xc20 && v == 0x21));
    // BSpec step 6.k: AUX-less ALPM MAC LFPS transmission enabled on all 4 C10 transmitters.
    for lane in 0..2u8 {
        for addr in [0x800u16, 0xa00u16] {
            assert!(
                bus.c10_writes.iter().any(|&(l, a, v)| l == lane && a == addr && (v & 0x02) != 0),
                "missing CONTROL0_MAC_TRANSMIT_LFPS write on lane {lane} reg {addr:#x}"
            );
        }
    }
    assert_eq!(bus.regs[&0x16fa2c], 0x80f0_0069);
    assert_eq!(bus.regs[&0x16fa30], 0x0313_1313);
    assert!(!bus.blc_enabled_before_stream);

    let period = conn.start_stream(&mut bus).unwrap();
    assert_eq!(period, 8334);
    assert!(bus.link_m1_relatched_after_normal);
    assert_eq!(bus.regs[&0x45230], (200 << 16) | (1 << 12) | (1 << 4) | 1);
    assert_eq!(bus.regs[&0x45234], (364 << 20) | (810 << 8) | 2);
    assert_eq!(bus.dpcd[&0x107], 0x80);
    assert!(!bus.blc_enabled_before_stream);
    assert_eq!(bus.regs[&0x60a70], 1 << 31);
    assert_eq!(bus.regs[&0x60420], (1 << 31) | (1 << 29) | 58);
    assert_ne!(bus.regs[&0xc7204] & (1 << 2), 0);
    // PIN-enable OLED (general_cap1=0x9b, bit 2 = 0) does not write DPCD 0x720.
    assert_eq!(bus.dpcd.get(&0x720).copied().unwrap_or(0), 0);

    // Display 30 Panel Replay SU + Early Transport enables on first flip and
    // programs PLANE_SEL_FETCH, PSR2_MAN_TRK_CTL, PIPE_SRCSZ_ERLY_TPT, and
    // TRANS_PUSH_SEND | LNL_TRANS_PUSH_PSR_PR_EN on every subsequent flip.
    bus.regs.insert(0x45780, 0x0062_0000);
    bus.regs.insert(0x45784, 0x0087_0073);
    bus.regs.insert(0x45788, 0x0087_0087);
    bus.regs.insert(0x4578c, 0x0000_0001);
    conn.arm_linear(&mut bus, &dp_mode, 0x0800_0000).unwrap();
    assert_eq!(bus.dpcd[&0x116], 0x07);
    assert_eq!([bus.dpcd[&0x1b0], bus.dpcd[&0x1b1], bus.dpcd[&0x1b2]], [0xfb, 0x02, 0x00]);
    assert_eq!(bus.regs[&0x60800], 0x0000_0001);
    assert_eq!(bus.regs[&0x60860], 0x0400_0000);
    assert_eq!(bus.regs[&0x60900], 0x0800_0000);
    assert_eq!(bus.regs[&0x60910], 0x8000_0707);
    assert_eq!(bus.regs[&0x60948], 0x0000_0011);
    assert_eq!(bus.regs[&0x60950], 0xc004_0011);
    assert_eq!(bus.regs[&0x60954], 0x0000_0003);
    assert_eq!(bus.regs[&0x70890], 0x8000_0000);
    assert_eq!(bus.regs[&0x70898], 0x0707_0b3f);
    assert_eq!(bus.regs[&0x70074], 0x0b3f_0707);
    assert_eq!(bus.regs[&0x600a0], 0x4000_0000);
    assert_eq!(bus.regs[&0x60a70], 0xc001_0000);
    // Clear TRANS_PUSH_SEND as hardware does after frame transmission, then arm frame 2.
    bus.regs.insert(0x60a70, 0x8001_0000);
    conn.arm_linear(&mut bus, &dp_mode, 0x0940_0000).unwrap();
    assert_eq!(bus.regs[&0x7019c], 0x0940_0000);
    assert_eq!(bus.regs[&0x60910], 0x8000_0707);
    assert_eq!(bus.regs[&0x60a70], 0xc001_0000);

    conn.stop_transport(&mut bus).unwrap();
    assert_eq!(bus.regs[&0x600a0], 0);
    assert_eq!(bus.regs[&0x70890], 0);
    assert_eq!(bus.regs[&0x60910], 0);
    assert_eq!(bus.regs[&0x60954], 0);
    assert_eq!(bus.dpcd[&0x1b0], 0);
    assert_eq!(bus.dpcd[&0x116], 0);
    assert_eq!(bus.regs[&0x60420], 0);
    assert_eq!(bus.regs[&0x60a70], 0);
    assert_eq!(bus.regs[&0xc7204] & 0x5, 0);
    assert_eq!(bus.regs[&0x64000] & ((1 << 31) | (1 << 29)), 0);
    assert_eq!(bus.regs[&0x16fa60] & 0xff00_0100, 0);
    conn.release(&mut bus).unwrap();
    clock.restore(&mut bus).unwrap();
    assert_eq!(bus.regs[&0x46070], 0x13);
    pw.release(&mut bus).unwrap();
}

#[test]
fn panther_lake_pkg_c_latency_matches_linux_value() {
    // ThinkPad X1 Carbon Gen 14 fused latencies: LP0=0, LP1=98, LP2=115, LP3..5=135 us.
    // WaWmMemoryReadLatency adds +6 us -> max 141 us, +4 us = 145 us (0x91).
    assert_eq!(dp_aux::pkg_c_latency(0x0062_0000, 0x0087_0073, 0x0087_0087), 0x91);
    assert_eq!(dp_aux::pkg_c_latency(0x0010_0004, 0, 0), 20);
}

#[test]
fn xe3lpd_dmc_parses_loads_and_toggles_dc6_wakelock() {
    use std::collections::BTreeMap;
    // Build a minimal valid CSS (128 B) + Package v2 (400 B) + Main & Pipe A v3 sections.
    let mut img = vec![0u8; 128 + 400];
    img[128] = 100; // 100 dwords = 400 bytes
    img[129] = 2; // package header v2
    img[128 + 12..128 + 16].copy_from_slice(&2u32.to_le_bytes());
    let main_off_dwords = 0u32;
    let pipe_a_off_dwords = (256u32 + 8) / 4;
    // Entry 0: Main DMC (id=0, '**')
    let e0 = 128 + 16;
    img[e0 + 1] = 0;
    img[e0 + 2] = b'*';
    img[e0 + 3] = b'*';
    img[e0 + 4..e0 + 8].copy_from_slice(&main_off_dwords.to_le_bytes());
    // Entry 1: Pipe A DMC (id=1, '**')
    let e1 = e0 + 12;
    img[e1 + 1] = 1;
    img[e1 + 2] = b'*';
    img[e1 + 3] = b'*';
    img[e1 + 4..e1 + 8].copy_from_slice(&pipe_a_off_dwords.to_le_bytes());

    let push_section = |buf: &mut Vec<u8>, start: u32, pairs: &[(u32, u32)], words: &[u32]| {
        let mut hdr = [0u8; 256];
        hdr[0..4].copy_from_slice(b">>@@");
        hdr[4] = 64; // header_len in dwords (256 bytes)
        hdr[5] = 3; // header_ver = 3
        hdr[12..16].copy_from_slice(&(words.len() as u32).to_le_bytes());
        hdr[20..24].copy_from_slice(&start.to_le_bytes());
        hdr[92..96].copy_from_slice(&(pairs.len() as u32).to_le_bytes());
        for (i, &(a, v)) in pairs.iter().enumerate() {
            hdr[96 + i * 4..100 + i * 4].copy_from_slice(&a.to_le_bytes());
            hdr[176 + i * 4..180 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&hdr);
        for &w in words {
            buf.extend_from_slice(&w.to_le_bytes());
        }
    };
    push_section(
        &mut img,
        0x80000,
        &[(0x8f074, 0x0008_6fc0), (0x8f034, 0xc003_b400)],
        &[0x1122_3344, 0x5566_7788],
    );
    push_section(
        &mut img,
        0x90000,
        &[(0x5f074, 0x0009_7fc0), (0x5f03c, 0xc003_2b00), (0x5f00c, 0x0824_0708)],
        &[0xaabb_ccdd],
    );

    assert!(intel_dmc::parse_section(&img[..100], 0).is_none());
    let main = intel_dmc::parse_section(&img, intel_dmc::DMC_ID_MAIN).unwrap();
    assert_eq!(main.start_mmioaddr, 0x80000);
    assert_eq!(main.payload.len(), 8);
    let pipe_a = intel_dmc::parse_section(&img, intel_dmc::DMC_ID_PIPE_A).unwrap();
    assert_eq!(pipe_a.start_mmioaddr, 0x90000);
    assert_eq!(pipe_a.payload.len(), 4);

    struct DmcBus {
        regs: BTreeMap<u32, u32>,
        now: u64,
    }
    impl intel_guc_upload::Bus for DmcBus {
        type Fault = ();
        fn read(&mut self, reg: u32) -> Result<u32, ()> {
            Ok(self.regs.get(&reg).copied().unwrap_or(0))
        }
        fn write(&mut self, reg: u32, val: u32) -> Result<(), ()> {
            if reg == intel_dmc::DMC_WAKELOCK1_CTL {
                let ack = if (val & intel_dmc::DMC_WAKELOCK_CTL_REQ) != 0 {
                    intel_dmc::DMC_WAKELOCK_CTL_ACK
                } else {
                    0
                };
                self.regs.insert(reg, val | ack);
            } else {
                self.regs.insert(reg, val);
            }
            Ok(())
        }
        fn now_ns(&mut self) -> u64 {
            self.now += 1000;
            self.now
        }
        fn relax(&mut self) {}
        fn publish(&mut self) {}
    }

    let mut bus = DmcBus {
        regs: [(intel_dmc::DMC_WAKELOCK_CFG, 1)].into(),
        now: 0,
    };
    assert!(intel_dmc::load_xe3lpd(&mut bus, &img).unwrap());
    assert_eq!(bus.regs[&0x80000], 0x1122_3344);
    assert_eq!(bus.regs[&0x80004], 0x5566_7788);
    assert_eq!(bus.regs[&0x8f034], 0xc003_b400);
    assert_eq!(bus.regs[&0x90000], 0xaabb_ccdd);
    assert_eq!(bus.regs[&0x5f074], 0x0009_7fc0);
    assert_eq!(bus.regs[&0x5f00c], 0x0824_0708);
    // Unused Pipe A event handlers disabled with FALSE event, matching Linux.
    assert_eq!(bus.regs[&0x5f03c], 0x8003_0100);
    assert_eq!(bus.regs[&intel_dmc::PIPEDMC_CONTROL], 1);
    assert_eq!(bus.regs[&intel_dmc::DMC_WAKELOCK_CFG], (1 << 31) | 1);
    assert_eq!(
        bus.regs[&intel_dmc::DMC_WAKELOCK1_CTL],
        intel_dmc::DMC_WAKELOCK_CTL_REQ | intel_dmc::DMC_WAKELOCK_CTL_ACK
    );

    assert!(intel_dmc::enable_dc6(&mut bus).unwrap());
    assert_eq!(bus.regs[&intel_dmc::DC_STATE_EN], intel_dmc::DC_STATE_EN_UPTO_DC6);
    assert_eq!(bus.regs[&intel_dmc::DMC_WAKELOCK1_CTL], 0);

    // Non-display30 path never touches wakelock.
    intel_dmc::with_wakelock(&mut bus, false, |b| {
        assert_eq!(b.regs[&intel_dmc::DMC_WAKELOCK1_CTL], 0);
    });
    // Display 30 path acquires wakelock during closure and releases afterward.
    intel_dmc::with_wakelock(&mut bus, true, |b| {
        assert_eq!(
            b.regs[&intel_dmc::DMC_WAKELOCK1_CTL],
            intel_dmc::DMC_WAKELOCK_CTL_REQ | intel_dmc::DMC_WAKELOCK_CTL_ACK
        );
    });
    assert_eq!(bus.regs[&intel_dmc::DMC_WAKELOCK1_CTL], 0);

    intel_dmc::suspend_dc6(&mut bus).unwrap();
    assert_eq!(bus.regs[&intel_dmc::DC_STATE_EN], 0);
    assert_ne!(
        bus.regs[&intel_dmc::DMC_WAKELOCK1_CTL] & intel_dmc::DMC_WAKELOCK_CTL_REQ,
        0
    );

    intel_dmc::shutdown(&mut bus).unwrap();
    assert_eq!(bus.regs[&intel_dmc::PIPEDMC_CONTROL], 0);
    assert_eq!(bus.regs[&intel_dmc::DMC_WAKELOCK1_CTL], 0);
    assert_eq!(bus.regs[&intel_dmc::DMC_WAKELOCK_CFG], 1);
}
