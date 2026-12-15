//! Exercise the Bus::ring_owner path with fallible DMA and command receipts.
use super::*;
use core::cell::Cell;

const BASE: u64 = 0x100000;
const EP0: usize = 0xf000;

struct Hardware {
    owner: model::Host,
    words: Vec<u32>,
    writes: Vec<usize>,
    regs: Vec<(usize, u32)>,
    fail_word: Option<usize>,
    fail_reg: Option<usize>,
    reject: Option<u8>,
    event: usize,
    command: usize,
    late: Option<u64>,
    clock: Cell<u64>,
}

impl Hardware {
    fn emit(&mut self, event: Trb) {
        let at = self.event * 4;
        self.words[at..at + 4].copy_from_slice(&[
            event.parameter as u32,
            (event.parameter >> 32) as u32,
            event.status,
            event.control | 1,
        ]);
        self.event += 1;
    }

    fn transfer(&mut self, ep: u8, address: u64, code: u32) {
        self.emit(Trb::new(
            32,
            address,
            code << 24,
            1 << 24 | u32::from(ep) << 16,
        ));
    }
}

impl Bus for Hardware {
    fn ring_owner(&mut self) -> Option<&mut dyn RingOwner> {
        Some(&mut self.owner)
    }
    fn base(&self) -> u64 {
        BASE
    }
    fn read_reg(&mut self, offset: usize) -> Result<u32> {
        Ok(match offset {
            0 => 0x0100_0040,
            4 => 0x0100_0008,
            0x10 | 0x48 => 1,
            0x14 => 0x2000,
            0x18 => 0x1000,
            0x44 => u32::from(!self.regs.contains(&(0x40, 1))),
            _ => 0,
        })
    }
    fn write_reg(&mut self, offset: usize, value: u32) -> Result<()> {
        self.regs.push((offset, value));
        if self.fail_reg == Some(offset) {
            return Err(Error::Backend);
        }
        match (offset, value) {
            (0x2000, 0) => {
                let ptr = COMMAND + self.command * 16;
                self.command += 1;
                let kind = (self.words[ptr / 4 + 3] >> 10 & 63) as u8;
                if kind == 15
                    && let Some(address) = self.late
                {
                    self.transfer(1, address, 26);
                }
                if kind == 16 && self.late.is_some() {
                    self.transfer(1, BASE + EP0 as u64 + 32, 1);
                }
                let code = if Some(kind) == self.reject { 5 } else { 1 };
                self.emit(Trb::new(33, BASE + ptr as u64, code << 24, 1 << 24));
            }
            (0x2004, 1) if self.late.is_none() => {
                let status = (self.owner.dequeue(1, 1, 0)? & !1) - 16;
                self.transfer(1, status, 1);
            }
            _ => {}
        }
        Ok(())
    }
    fn read_word(&mut self, offset: usize) -> Result<u32> {
        Ok(self.words[offset / 4])
    }
    fn write_word(&mut self, offset: usize, value: u32) -> Result<()> {
        if self.fail_word == Some(self.writes.len()) {
            return Err(Error::Backend);
        }
        self.writes.push(offset);
        self.words[offset / 4] = value;
        Ok(())
    }
    fn read_bytes(&mut self, _: usize, out: &mut [u8]) -> Result<()> {
        out.fill(0);
        Ok(())
    }
    fn write_bytes(&mut self, _: usize, _: &[u8]) -> Result<()> {
        Ok(())
    }
    fn acquire(&mut self) {}
    fn publish(&mut self) {}
    fn now_ns(&self) -> u64 {
        self.clock.update(|n| n + 600_000_000);
        self.clock.get()
    }
}

fn controller() -> Controller<Hardware> {
    let hw = Hardware {
        owner: model::Host::new(BASE + COMMAND as u64).unwrap(),
        words: alloc::vec![0;0x100000/4],
        writes: Vec::new(),
        regs: Vec::new(),
        fail_word: None,
        fail_reg: None,
        reject: None,
        event: 0,
        command: 0,
        late: None,
        clock: Cell::new(0),
    };
    let mut c = Controller::from_reset_handoff(hw, crate::ethernet::Selection::Auto).unwrap();
    c.slots[1] = Some(Slot {
        speed: 1,
        translator: 0,
        identity: None,
        generation: 1,
        capture_region: None,
        recording: None,
        capture: Vec::new(),
        video_config: None,
        video: Vec::new(),
        audio: None,
        storage: Vec::new(),
        route: Route::root(1).unwrap(),
        parent: None,
        failed: false,
        hid: Vec::new(),
    });
    c.owner().unwrap().enable(1).unwrap();
    c.owner().unwrap().address(1).unwrap();
    c.bind(1, 1, 0, EP0).unwrap();
    c.bus.words[(slot_base(1) + c.context) / 4] = 1;
    c.bus.writes.clear();
    c.bus.regs.clear();
    c
}

#[test]
fn ack_only_the_dispatched_prefix_and_freeze_on_ambiguous_erdp() {
    for fail in [None, Some(0x44), Some(0x1020), Some(0x1038), Some(0x103c)] {
        let mut c = controller();
        c.bus.emit(Trb::new(34, 1 << 24, 1 << 24, 0));
        c.bus.emit(Trb::new(34, 2 << 24, 1 << 24, 0));
        c.bus.fail_reg = fail;
        assert_eq!(
            c.refresh_ports(),
            Err(if fail.is_some() {
                Error::Backend
            } else {
                Error::Completion
            })
        );
        assert_eq!(c.events, (usize::from(fail.is_none()), true));
        if fail.is_none() {
            assert_eq!(
                c.bus.regs,
                [
                    (0x44, 8),
                    (0x1020, 1),
                    (0x1038, BASE as u32 + 16 + 8),
                    (0x103c, 0)
                ]
            );
        }
        let count = c.bus.regs.len();
        assert_eq!(c.drain(0), Err(Error::Controller));
        assert_eq!(c.bus.regs.len(), count);
    }
}

#[test]
fn invalid_hid_events_leave_both_payload_and_ring_charged() {
    let mut c = controller();
    let (ring, payload) = hid_dma(1, 0);
    c.bind(1, 3, 0, ring).unwrap();
    c.slots[1].as_mut().unwrap().hid.push(HidChannel {
        reports: 0,
        rejected: 0,
        interface: 0,
        endpoint: 3,
        packet: 8,
        pending: VecDeque::new(),
        next_buffer: 0,
        depth: 1,
        state: Hid::Keyboard(Keyboard::default()),
    });
    c.submit_interrupt(1, 0).unwrap();
    let address = BASE + ring as u64;
    let valid = Trb::new(32, address, 1 << 24, 1 << 24 | 3 << 16);
    for bad in [
        Trb {
            parameter: address + 16,
            ..valid
        },
        Trb {
            control: valid.control | 4,
            ..valid
        },
        Trb {
            status: 13 << 24 | 9,
            ..valid
        },
        Trb {
            status: 6 << 24,
            ..valid
        },
        Trb {
            status: 1 << 24 | 1,
            ..valid
        },
    ] {
        assert_eq!(c.transfer_event(bad), Err(Error::Completion));
        assert_eq!(
            c.slots[1].as_ref().unwrap().hid[0].pending,
            [(address, payload)]
        );
        assert_eq!(c.owner().unwrap().submit(address, 254, 1), Err(Error::Busy));
    }
    c.transfer_event(valid).unwrap();
    assert_eq!(
        c.slots[1].as_ref().unwrap().hid[0].pending,
        [(address + 16, payload)]
    );
}

#[test]
fn each_command_and_control_store_or_doorbell_failure_pins_its_owner() {
    for (command, words) in [(true, 4), (false, 12)] {
        for failure in 0..=words {
            let mut c = controller();
            if failure == words {
                c.bus.fail_reg = Some(if command { 0x2000 } else { 0x2004 });
            } else {
                c.bus.fail_word = Some(failure);
            }
            if command {
                assert_eq!(c.command(Trb::new(9, 0, 0, 0)), Err(Error::Backend));
                assert!(c.command_wait.is_some());
            } else {
                assert_eq!(c.keyboard_report(1, 0, 1), Err(Error::Backend));
                assert!(c.control_wait.is_some());
                assert_eq!(c.bus.writes.contains(&(EP0 + 12)), failure == words);
            }
            assert!(c.failed);
            let base = BASE + if command { COMMAND } else { EP0 } as u64;
            assert!(c.owner().unwrap().position(base, 0).is_ok());
            assert_eq!(c.command(Trb::new(9, 0, 0, 0)), Err(Error::Controller));
        }
    }
}

#[test]
fn timed_out_control_accepts_stopped_stage_or_empty_tail_and_late_status_only_while_fencing() {
    for pos in [0, 16, 32, 48] {
        let mut c = controller();
        let pointer = BASE + EP0 as u64 + pos;
        c.bus.late = Some(pointer);
        assert_eq!(c.keyboard_report(1, 0, 1), Err(Error::Timeout));
        assert_eq!(c.bus.command, 2);
        assert_eq!(
            c.transfer_event(Trb::new(32, pointer, 26 << 24, 1 << 24 | 1 << 16)),
            Err(Error::Completion)
        );
        c.bus.late = None;
        c.keyboard_report(1, 0, 2).unwrap();
    }
}

#[test]
fn failed_capture_drop_keeps_ready_buffer_and_never_rings_again() {
    let mut c = controller();
    let config = crate::configuration::Configuration::parse(include_bytes!(
        "../../tests/fixtures/xplay-audio-config.bin"
    ))
    .unwrap();
    c.slots[1].as_mut().unwrap().capture =
        crate::audio::CaptureProfile::discover(&config, 0).unwrap();
    let (id, profile) = c.microphones().next().unwrap();
    c.start_capture(id, profile).unwrap();
    c.bus.words[(slot_base(1) + usize::from(profile.endpoint.context_index()) * c.context) / 4] = 1;
    let ring = BASE + storage::arena(1) as u64;
    c.bus.transfer(profile.endpoint.context_index(), ring, 1);
    c.drain(1).unwrap();
    c.bus.reject = Some(12);
    assert_eq!(c.stop_capture(id), Err(Error::Completion));
    assert_eq!(c.bus.command, 4); // Configure, Stop, Set TR Dequeue, failed Drop
    let before = c.bus.regs.len();
    assert_eq!(c.read_capture(id, &mut [0; 256]), Err(Error::Controller));
    assert_eq!(c.start_capture(id, profile), Err(Error::Controller));
    assert_eq!(c.bus.regs.len(), before);
    assert!(c.slots[1].as_ref().unwrap().recording.is_some());
    assert!(
        c.owner()
            .unwrap()
            .dequeue(1, profile.endpoint.context_index(), 0)
            .is_ok()
    );
}

#[test]
fn disable_fences_idle_peers_and_keeps_bindings_until_slot_confirmation() {
    for reject in [None, Some(10)] {
        let mut c = controller();
        c.bind(1, 3, 1, 0x20000).unwrap();
        c.bind(1, 3, 2, 0x21000).unwrap();
        c.bind(1, 5, 0, 0x22000).unwrap();
        for (ep, state) in [(1, 1), (3, 2), (5, 3)] {
            c.bus.words[(slot_base(1) + ep * c.context) / 4] = state;
        }
        c.bus.reject = reject;
        let result = c.disable_slot(1);
        let mut commands = Vec::new();
        for i in 0..c.bus.command {
            let at = COMMAND / 4 + 4 * i;
            let words = &c.bus.words[at..at + 4];
            commands.push((
                words[3] >> 10 & 63,
                words[3] >> 16 & 31,
                words[2] >> 16,
                words[0],
            ));
        }
        assert_eq!(
            commands,
            [
                (15, 1, 0, 0),
                (16, 1, 0, BASE as u32 + EP0 as u32 + 1),
                (14, 3, 0, 0),
                (16, 3, 1, BASE as u32 + 0x20003),
                (16, 3, 2, BASE as u32 + 0x21003),
                (16, 5, 0, BASE as u32 + 0x22001),
                (10, 0, 0, 0),
            ]
        );
        if reject.is_some() {
            assert_eq!(result, Err(Error::Completion));
            assert!(c.failed);
            assert_eq!(c.owner().unwrap().bindings(1).unwrap().len(), 4);
        } else {
            result.unwrap();
            assert!(c.owner().unwrap().bindings(1).unwrap().is_empty());
        }
    }
}

#[test]
fn wrapped_control_publishes_link_and_new_cycle_before_setup() {
    let mut c = controller();
    let base = BASE + EP0 as u64;
    let owner = c.owner().unwrap();
    owner.submit(base, 254, 1).unwrap();
    owner.published(base).unwrap();
    for index in 0..254 {
        owner.complete(1, 1, base + index * 16).unwrap();
    }
    c.keyboard_report(1, 0, 1).unwrap();
    let setup = EP0 + 254 * 16;
    let link = setup + 16;
    assert_eq!(c.bus.words[link / 4], base as u32);
    assert_eq!(c.bus.words[link / 4 + 3], 6 << 10 | 3);
    assert_eq!(c.bus.words[setup / 4 + 3] & 1, 1);
    assert_eq!(c.bus.words[EP0 / 4 + 3] & 1, 0);
    assert_eq!(c.bus.words[EP0 / 4 + 7] & 1, 0);
    assert_eq!(c.bus.writes.last(), Some(&(setup + 12)));
}
