// SPDX-License-Identifier: GPL-2.0
//! Compare C67D and C67E command streams with the AluminOS implementation.
pub mod derpl_bridge {
    include!(concat!(env!("OUT_DIR"), "/nvidia_gpu_ctrl_bridge.rs"));
}

#[allow(dead_code)]
#[path = "../../../kernel/src/nvidia/nvidia_display.rs"]
mod display;

#[path = "../../../drivers/linux-a2000/scanout.rs"]
mod ga106;

#[test]
fn ga106_primary_and_flip_match_aluminos_display_commands() {
    use ga106::{Layout, Mode, Plane, Surface};
    for (width, height) in [
        (1, 1),
        (1366, 768),
        (1920, 1080),
        (3840, 2160),
        (8192, 8192),
    ] {
        let old = display::Surface::new(width, height).unwrap();
        let surface =
            Surface::new(width, height, old.pitch, Layout::Linear, old.bytes as u64).unwrap();
        for window in 0..32 {
            let plane = Plane::new(window, 9).unwrap();
            let mask = (1 << window) | 1;
            let mut reference = vec![0x60000001];
            for (method, value) in old
                .methods(7)
                .unwrap()
                .into_iter()
                .chain(old.primary_window().unwrap())
            {
                // Linux C67E primary() emits fixed-width composition/ILUT slots
                // (0x2f0, 0x2f4, 0x440, 0x448), zeroed when ilut is None.
                if method == 0x444 {
                    reference.extend_from_slice(&[(1 << 18) | 0x440, 0]);
                }
                reference.extend_from_slice(&[(1 << 18) | method, value]);
                if method == 0x2ec {
                    reference.extend_from_slice(&[(1 << 18) | 0x2f0, 0, (1 << 18) | 0x2f4, 0]);
                } else if method == 0x444 {
                    reference.extend_from_slice(&[(1 << 18) | 0x448, 0]);
                }
            }
            reference.extend_from_slice(&[0x4021c, 9, 0x40220, 256]);
            reference.extend_from_slice(&display::window_update(mask));
            assert_eq!(
                plane.primary(surface, 7, None, 256, mask).unwrap().as_slice(),
                reference
            );
            for (mode, legacy) in [
                (Mode::Fifo, display::PresentMode::Fifo),
                (Mode::Immediate, display::PresentMode::Immediate),
            ] {
                let slot = 1024 + window * 32;
                assert_eq!(
                    plane.flip(surface, 7, slot, mode).unwrap(),
                    display::present_window_mode(old, 7, 9, slot, window, legacy).unwrap()
                );
            }
        }
    }
    assert_eq!(ga106::ARMED, display::WINDOW_NOTIFIER_PENDING);
}

#[test]
fn ga106_tiled_boundary_and_commands_match_aluminos() {
    use ga106::{Layout, Mode, Plane, Surface};
    let plane = Plane::new(1, 3).unwrap();
    for block in 0..=6 {
        let rows = 8u64 << block;
        let alignment = (512u64 << block).max(4096);
        for height in [1, 720, 721, 1080, 2160, 8192] {
            let needed = u64::from(height).next_multiple_of(rows) * 5120;
            let bytes = needed.next_multiple_of(alignment);
            for len in [0, bytes - 1, bytes, bytes + 4096, bytes + alignment] {
                let old = display::BlockLinearSurface::new(1280, height, 5120, block, len);
                let new = Surface::new(1280, height, 5120, Layout::BlockLinear(block), len);
                assert_eq!(
                    new.is_ok(),
                    old.is_ok(),
                    "block={block} height={height} len={len}"
                );
                if let (Ok(surface), Ok(reference)) = (new, old) {
                    assert_eq!(
                        plane.flip(surface, 2, 1024, Mode::Immediate).unwrap(),
                        display::present_blocklinear_mode(
                            reference,
                            2,
                            3,
                            1024,
                            1,
                            display::PresentMode::Immediate
                        )
                        .unwrap()
                    );
                }
            }
        }
    }
}

#[path = "../../../drivers/linux-a2000/modes.rs"]
mod modes;

fn raster(t: aluminos_display::edid::Timing) -> modes::Raster {
    use modes::Axis;
    modes::Raster::new(
        Axis {
            active: t.width,
            sync_start: t.hsync_start,
            sync_end: t.hsync_end,
            total: t.htotal,
            positive: t.hsync_positive,
        },
        Axis {
            active: t.height,
            sync_start: t.vsync_start,
            sync_end: t.vsync_end,
            total: t.vtotal,
            positive: t.vsync_positive,
        },
        t.pixel_clock_hz,
        t.pixel_clock_hz,
    )
    .unwrap()
}

fn words(pairs: impl IntoIterator<Item = (u32, u32)>) -> Vec<u32> {
    pairs
        .into_iter()
        .flat_map(|(method, value)| [(1 << 18) | method, value])
        .collect()
}

fn primary_usage_with_ilut(old: display::Raster, window: u32) -> [(u32, u32); 3] {
    let mut usage = old.primary_usage(window).unwrap();
    // Linux C67D usage() also sets ILUT_ALLOWED_TRUE (1 << 16) for FP16 cursor blending.
    usage[2].1 |= 1 << 16;
    usage
}

#[test]
fn ga106_core_head_and_primary_usage_match_aluminos() {
    use aluminos_display::edid::{Timing, cta_timing};
    // Include a UHD60 timing and a reduced-blanking timing with mixed sync polarity.
    let extra = [
        Timing {
            width: 3840,
            height: 2160,
            htotal: 4400,
            vtotal: 2250,
            hsync_start: 4016,
            hsync_end: 4104,
            vsync_start: 2168,
            vsync_end: 2178,
            hsync_positive: true,
            vsync_positive: true,
            pixel_clock_hz: 594_000_000,
        },
        Timing {
            width: 2560,
            height: 1440,
            htotal: 2720,
            vtotal: 1481,
            hsync_start: 2608,
            hsync_end: 2640,
            vsync_start: 1443,
            vsync_end: 1448,
            hsync_positive: true,
            vsync_positive: false,
            pixel_clock_hz: 241_500_000,
        },
    ];
    for t in (1..=127).filter_map(cta_timing).chain(extra) {
        let old = display::Raster::checked(t, t.pixel_clock_hz).unwrap();
        let new = raster(t);
        for window in 0..32 {
            let head = window % 8;
            let id = 1 << (31 - window);
            let output = modes::Output::new(new, id, 1, 8, head, window).unwrap();
            let olut_ctx = 0x2000 + head * 0x400 + 0x288;
            let mut methods = Vec::with_capacity(30);
            for (method, value) in old
                .methods(head)
                .unwrap()
                .into_iter()
                .chain(old.primary_head(head, id).unwrap())
            {
                // Linux C67D head_setup() emits fixed-width OLUT slots
                // (0x280, 0x284, 0x28c), zeroed when olut is None.
                if method == olut_ctx {
                    methods.push((olut_ctx - 8, 0));
                    methods.push((olut_ctx - 4, 0));
                }
                methods.push((method, value));
                if method == olut_ctx {
                    methods.push((olut_ctx + 4, 0));
                }
            }
            assert_eq!(output.head_setup(None).as_slice(), words(methods));
            assert_eq!(
                output.usage().as_slice(),
                words(primary_usage_with_ilut(old, window))
            );
        }
    }
}

#[test]
fn ga106_core_phases_match_aluminos_for_four_heads() {
    use modes::{Commit, Output, Phase};
    let t = aluminos_display::edid::cta_timing(16).unwrap();
    let old = display::Raster::checked(t, t.pixel_clock_hz).unwrap();
    let new = raster(t);
    assert_eq!(modes::PROBE, display::CORE_PROBE);
    for status in 0..4 {
        let value = (status << 30) | 512;
        assert_eq!(
            modes::finished(value).ok(),
            display::completion_progress(value).ok().map(|n| n == 4)
        );
    }
    for slot in (0..4096).step_by(16) {
        assert_eq!(
            modes::update(9, slot, 0).unwrap(),
            display::core_update(9, slot).unwrap()
        );
    }
    for protocol in [1, 2, 5, 8, 9] {
        let routes = [
            (1, 3, 5, 31),
            (1 << 31, 1, 7, 0),
            (4, 2, 0, 3),
            (64, 0, 1, 15),
        ];
        let outputs = routes.map(|(id, sor, head, window)| {
            Output::new(new, id, sor, protocol, head, window).unwrap()
        });
        let commit = Commit::new(&outputs).unwrap();
        let mask = routes.iter().fold(0, |mask, &(_, _, _, w)| mask | (1 << w));
        assert_eq!(commit.windows(), mask);
        for phase in [
            Phase::Bind,
            Phase::Route,
            Phase::Enable,
            Phase::Disable,
            Phase::Unroute,
        ] {
            let mut reference = Vec::new();
            for (_, sor, head, window) in routes {
                let route = if phase == Phase::Bind {
                    (0x1000 + window * 128, head)
                } else {
                    display::routed_output(sor, head, protocol, phase != Phase::Unroute).unwrap()
                };
                reference.extend(words([route]));
                if phase == Phase::Enable {
                    reference.extend(words(primary_usage_with_ilut(old, window)));
                }
                if phase == Phase::Disable {
                    let plane = ga106::Plane::new(window, 9).unwrap();
                    let mut detach = vec![0x60000001];
                    detach.extend(words((0..6).map(|p| (0x240 + p * 4, 0))));
                    detach.extend(words([(0x21c, 9), (0x220, 256)]));
                    detach.extend(display::window_update(mask));
                    assert_eq!(plane.disable(256, mask).unwrap().as_slice(), detach);
                    assert!(plane.disable(256, mask ^ (1 << window)).is_err());
                    assert!(plane.disable(257, mask).is_err());
                }
            }
            let interlock = if matches!(phase, Phase::Enable | Phase::Disable) {
                mask
            } else {
                0
            };
            reference.extend(display::interlocked_update(9, 48, interlock).unwrap());
            assert_eq!(
                commit.encode(phase, 9, 48, &mut [0; 43]).unwrap(),
                reference
            );
        }
    }
}

#[path = "../../../drivers/linux-a2000/edid.rs"]
mod edid;

fn checksum(base: &mut [u8; 128]) {
    base[127] = base[..127].iter().copied().fold(0, u8::wrapping_sub);
}

fn rf10t_timing_block() -> [u8; 128] {
    // Synthetic EDID using the RF10T mode observed in DRM state on Mind DP-2.
    let mut base = [0; 128];
    base[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
    base[18..21].copy_from_slice(&[1, 4, 0x80]);
    base[24] = 2;
    base[54..72].copy_from_slice(&[
        0x62, 0x40, 0x80, 130, 0x70, 0, 60, 0x50, 48, 32, 0x36, 0, 0, 0, 0, 0, 0, 0x1a,
    ]);
    checksum(&mut base);
    base
}

#[test]
fn ga106_preferred_timing_matches_rf10t_and_aluminos() {
    let mut base = rf10t_timing_block();
    let t = edid::preferred(&base).unwrap();
    assert_eq!((t.width, t.height, t.pixel_hz), (1920, 1280, 164_820_000));
    assert_eq!((t.hsync_start, t.hsync_end, t.htotal), (1968, 2000, 2050));
    assert_eq!((t.vsync_start, t.vsync_end, t.vtotal), (1283, 1289, 1340));
    assert!(t.hsync_positive && !t.vsync_positive);

    // Nonzero high bits in all four sync fields and both blanking fields.
    for extended in [false, true] {
        if extended {
            base[58] |= 4;
            base[61] |= 1;
            base[65] = 0x59;
            base[71] = 0x1c;
            checksum(&mut base);
        }
        let dtd = edid::preferred(&base).unwrap();
        let old = aluminos_display::edid::Edid::parse(&base)
            .unwrap()
            .preferred
            .unwrap();
        assert_eq!(
            aluminos_display::edid::Timing {
                pixel_clock_hz: dtd.pixel_hz,
                width: dtd.width,
                height: dtd.height,
                htotal: dtd.htotal,
                vtotal: dtd.vtotal,
                hsync_start: dtd.hsync_start,
                hsync_end: dtd.hsync_end,
                vsync_start: dtd.vsync_start,
                vsync_end: dtd.vsync_end,
                hsync_positive: dtd.hsync_positive,
                vsync_positive: dtd.vsync_positive,
            },
            old
        );
        raster(old);
    }
}

#[test]
fn ga106_preferred_rejects_bad_dtd_without_guessing_another_mode() {
    let mut base = rf10t_timing_block();
    for len in 0..128 {
        assert_eq!(edid::preferred(&base[..len]), None);
    }
    base[24] = 0;
    assert_eq!(edid::preferred(&base), None); // checksum
    checksum(&mut base);
    assert!(edid::preferred(&base).is_some()); // EDID 1.4
    base[19] = 3;
    checksum(&mut base);
    assert_eq!(edid::preferred(&base), None); // EDID 1.3
    base[24] = 2;
    base.copy_within(54..72, 72);
    checksum(&mut base);
    assert!(edid::preferred(&base).is_some());
    for (offset, value) in [
        (0, 1),
        (18, 2),
        (19, 2),
        (20, 0),
        (57, 80),
        (60, 8),
        (62, 0),
        (63, 0),
        (64, 0x30),
        (64, 0x06),
        (69, 1),
        (70, 1),
        (71, 0x9a),
        (71, 0x1b),
        (71, 0x3a),
        (71, 0x10),
    ] {
        let mut bad = base;
        bad[offset] = value;
        checksum(&mut bad);
        assert_eq!(edid::preferred(&bad), None, "byte {offset} value {value}");
    }
    base[54..56].fill(0);
    checksum(&mut base);
    assert_eq!(edid::preferred(&base), None);
}

#[path = "../../../drivers/linux-a2000/instance.rs"]
mod instance;

#[test]
fn ramht_matches_aluminos_for_notifier_and_vram() {
    let mut table = Box::new([0u32; 16384]);
    let mut expected = vec![0u8; 65536];
    let mut bindings = Vec::new();
    for (channel, handle, address, video, tiled) in [
        (0, 0xc1001002, 0x12345000, false, false),
        (0, 0xc1001403, 0x22345000, false, false),
        (1, 0xc1002101, 0x400000, true, false),
        (32, 0xc1002102, 0x800000, true, true),
    ] {
        let client = 0xc1000001;
        let size = if video { 0x400000 } else { 4096 };
        let entry = instance::Binding {
            client,
            channel,
            handle,
            address,
            size,
            video,
            tiled,
        };
        entry.insert(&mut table).unwrap();
        assert_eq!(entry.insert(&mut table), Err(instance::Error::Duplicate));
        bindings.push(display::Binding {
            client,
            channel,
            handle,
            address,
            bytes: size as usize,
            memory: if video {
                display::Memory::VideoRam
            } else {
                display::Memory::CoherentRam
            },
            layout: if tiled {
                display::Layout::BlockLinear
            } else {
                display::Layout::Pitch
            },
        });
    }
    display::instance_table(&mut expected, &bindings).unwrap();
    for (i, word) in table.iter().enumerate() {
        assert_eq!(word.to_le_bytes(), &expected[i * 4..i * 4 + 4], "word {i}");
    }
}

#[path = "../../../drivers/linux-a2000/channel.rs"]
mod channel;
#[path = "../../../drivers/linux-a2000/outputs.rs"]
mod outputs;

#[test]
fn r615_contiguous_memory_matches_aluminos_v13_01() {
    use derpl_bridge::nvidia_gpu_ctrl::{Object, nvctrl_memory};
    let base = 0x9a_1234_0000;
    for (ram, class_id, bytes) in [(true, 0x81, 4096), (false, 0x82, 0x860000)] {
        let obj = Object {
            seq: 5,
            client: outputs::CLIENT,
            parent: outputs::DEVICE,
            handle: 0xc100003e,
            class_id,
        };
        let mut reference = [0; 4096];
        assert_eq!(nvctrl_memory(obj, ram, base, bytes, 0, &mut reference), 0);
        let actual = if ram {
            channel::memory(obj.client, obj.parent, obj.handle, base)
        } else {
            channel::vram(obj.client, obj.parent, obj.handle, base, bytes)
        };
        assert_eq!(actual.unwrap(), &reference[56..120]);
    }
}

#[test]
fn r615_channel_allocations_match_aluminos_with_restricted_gr() {
    use derpl_bridge::nvidia_gpu_ctrl::{ChannelAllocation, Object, nvctrl_channel};
    struct Expected<'a>(&'a [u8]);
    impl outputs::Transport for Expected<'_> {
        fn exchange(
            &mut self,
            f: outputs::Function,
            payload: &mut [u8],
        ) -> Result<(), outputs::Error> {
            assert_eq!(f, outputs::Function::Alloc);
            assert_eq!(payload, self.0);
            Ok(())
        }
    }

    let obj = Object {
        seq: 5,
        client: outputs::CLIENT,
        parent: 0xc100a06c,
        handle: 0xc100c56f,
        class_id: 0xc56f,
    };
    for engine in [11, 1] {
        let a = ChannelAllocation {
            context: 0xc1009067,
            engine,
            instance: 0x1_1234_0000,
            userd: 0x1_1234_1000,
            methods: 0x81_abcd_0000,
            bytes: 0x5000,
            fifo: 0x220000,
        };
        let mut reference = [0; 4096];
        assert_eq!(nvctrl_channel(obj, a, false, &mut reference), 0);
        let build = if engine == 11 {
            compute_channel::channel
        } else {
            // Linux GR is unprivileged and denies privileged authentication.
            // Keep the CE physical addressing ban and both disabled notifiers.
            reference[108..112].copy_from_slice(&0x600180u32.to_le_bytes());
            reference[340..344].copy_from_slice(&0x14u32.to_le_bytes());
            gr_channel::channel
        };
        let params = build(
            a.context,
            1,
            a.fifo,
            a.instance,
            a.userd,
            a.methods,
            a.bytes as u32,
        )
        .unwrap();
        outputs::child(
            &mut Expected(&reference[56..88 + 376]),
            obj.parent,
            obj.handle,
            obj.class_id,
            &params,
        )
        .unwrap();
    }
}

#[test]
fn c67d_rm_envelopes_use_r615_layout() {
    struct Queue;
    impl outputs::Transport for Queue {
        fn exchange(
            &mut self,
            f: outputs::Function,
            payload: &mut [u8],
        ) -> Result<(), outputs::Error> {
            let at = |i| u32::from_le_bytes(payload[i..i + 4].try_into().unwrap());
            assert_eq!(at(0), outputs::CLIENT);
            match f {
                outputs::Function::Control => {
                    assert_eq!((at(4), at(8), at(16)), (0xc1002080, 0x20800a58, 56));
                    assert_eq!(&payload[20..40], &[0; 20]);
                    assert_eq!(&payload[40..], &channel::pushbuffer(0x100000).unwrap());
                }
                outputs::Function::Alloc => {
                    assert_eq!(
                        (at(4), at(8), at(12), at(20)),
                        (0xc100c670, 0xc100c67d, 0xc67d, 40)
                    );
                    assert_eq!(&payload[32..], &channel::core(42).unwrap());
                }
                _ => panic!("unexpected operation"),
            }
            Ok(())
        }
    }
    outputs::configure(
        &mut Queue,
        0x20800a58,
        &channel::pushbuffer(0x100000).unwrap(),
    )
    .unwrap();
    outputs::child(
        &mut Queue,
        0xc100c670,
        0xc100c67d,
        0xc67d,
        &channel::core(42).unwrap(),
    )
    .unwrap();
    assert_eq!(
        outputs::configure(&mut Queue, 0, &[0; 57]),
        Err(outputs::Error::Buffer)
    );
    assert_eq!(
        outputs::child(&mut Queue, 0, 0, 0, &[0; 41]),
        Err(outputs::Error::Buffer)
    );
}

#[path = "../../../drivers/linux-a2000/imp.rs"]
mod imp;
#[path = "../../../drivers/linux-a2000/route.rs"]
mod route;

#[test]
fn c67e_vram_and_first_window_match_aluminos() {
    let (desc, alloc) = channel::window(0x700000, 42).unwrap();
    assert_eq!(desc, display::window_pushbuffer(0x700000, 0).unwrap());
    assert_eq!(alloc, display::window_channel(42, 0).unwrap());
    let vram = |base, size| channel::vram(outputs::CLIENT, outputs::DEVICE, 0xc6000000, base, size);
    let params = vram(0x1840000, 1 << 24).unwrap();
    assert_eq!(&params[12..20], &[0x82, 0, 0, 0, 0, 2, 1, 0]);
    assert_eq!(&params[32..40], &(1u64 << 24).to_le_bytes());
    assert_eq!(&params[56..64], &(0x1840u64).to_le_bytes());
    for (base, bytes) in [
        (0, 65536),
        (4096, 65536),
        (65536, 0),
        (65536, 4096),
        ((1 << 40) - 65536, 131072),
    ] {
        assert!(vram(base, bytes).is_none());
    }
}

#[test]
fn display_control_does_not_target_the_subdevice() {
    struct Queue;
    impl outputs::Transport for Queue {
        fn exchange(
            &mut self,
            f: outputs::Function,
            payload: &mut [u8],
        ) -> Result<(), outputs::Error> {
            assert_eq!(f, outputs::Function::Control);
            assert_eq!(&payload[4..8], &outputs::DISPLAY.to_le_bytes());
            assert_eq!(&payload[8..12], &route::SET_HDMI_ENABLE.to_le_bytes());
            assert_eq!(payload[40 + 8], 1);
            Ok(())
        }
    }
    let mut buf = [0; 40 + 12];
    let init = |p: &mut [u8]| {
        p[8] = 1;
        Ok(())
    };
    let cmd = route::SET_HDMI_ENABLE;
    assert_eq!(
        outputs::object_control(&mut Queue, &mut buf, outputs::DISPLAY, cmd, 12, init).unwrap()[8],
        1
    );
    assert_eq!(
        outputs::object_control(&mut Queue, &mut buf, outputs::DISPLAY, cmd, 13, init),
        Err(outputs::Error::Buffer)
    );
}

#[test]
fn imp_uses_the_software_channel_and_complete_payload() {
    struct Queue;
    impl outputs::Transport for Queue {
        fn exchange(
            &mut self,
            f: outputs::Function,
            payload: &mut [u8],
        ) -> Result<(), outputs::Error> {
            assert_eq!(f, outputs::Function::Control);
            assert_eq!(&payload[4..8], &0xc100c372u32.to_le_bytes());
            assert_eq!(&payload[8..12], &0xc3720101u32.to_le_bytes());
            assert_eq!(&payload[16..20], &2048u32.to_le_bytes());
            assert_eq!(payload.len(), 40 + 2048);
            Ok(())
        }
    }
    let mut scratch = [0; outputs::BUFFER_SIZE];
    let timing = edid::preferred(&rf10t_timing_block()).unwrap();
    let mode = imp::Mode::new(timing, 0, 0).unwrap();
    let data = outputs::object_control(
        &mut Queue,
        &mut scratch,
        0xc1000000 | imp::CLASS,
        imp::COMMAND,
        imp::SIZE,
        |bytes| mode.encode(bytes).map_err(|_| outputs::Error::Buffer),
    )
    .unwrap();
    assert_eq!(mode.check(data), Err(imp::Error::Rejected));
}

#[path = "../../../drivers/linux-a2000/compute_channel.rs"]
mod compute_channel;
#[path = "../../../drivers/linux-a2000/copy.rs"]
mod copy;
#[path = "../../../drivers/linux-a2000/gr_channel.rs"]
mod gr_channel;
#[path = "../../../drivers/linux-a2000/video_channel.rs"]
mod video_channel;

#[path = "../../../drivers/linux-a2000/render_info.rs"]
mod render_info;

#[path = "../../../drivers/linux-a2000/nvk_va.rs"]
mod nvk_va;
#[path = "../../../drivers/linux-a2000/transfer.rs"]
mod transfer;

#[path = "../../../drivers/linux-a2000/direct.rs"]
mod direct;

#[allow(dead_code)]
#[path = "../../../drivers/linux-a2000/r615_args.rs"]
mod r615_args;
#[allow(dead_code)]
#[path = "../../../drivers/linux-a2000/r615_wire.rs"]
mod r615_wire;
#[allow(dead_code)]
#[path = "../../../drivers/linux-a2000/live_vm.rs"]
mod live_vm;
#[path = "../../../drivers/linux-a2000/fault_slot.rs"]
mod fault_slot;
#[path = "../../../drivers/linux-a2000/local.rs"]
mod local;

#[path = "../../../drivers/linux-a2000/rm_abi.rs"]
mod rm_abi;

#[path = "../../../drivers/linux-a2000/rm_client.rs"]
mod rm_client;
#[path = "../../../drivers/linux-a2000/rm_ctrl.rs"]
mod rm_ctrl;
#[path = "../../../drivers/linux-a2000/rm_caps.rs"]
mod rm_caps;
#[path = "../../../drivers/linux-a2000/rm_bus.rs"]
mod rm_bus;
#[path = "../../../drivers/linux-a2000/rm_gr.rs"]
mod rm_gr;
#[path = "../../../drivers/linux-a2000/rm_fb.rs"]
mod rm_fb;
#[path = "../../../drivers/linux-a2000/rm_map.rs"]
mod rm_map;
#[path = "../../../drivers/linux-a2000/rm_heap.rs"]
mod rm_heap;
#[path = "../../../drivers/linux-a2000/rm_dma.rs"]
mod rm_dma;
#[path = "../../../drivers/linux-a2000/rm_channel.rs"]
mod rm_channel;
#[path = "../../../drivers/linux-a2000/rm_event.rs"]
mod rm_event;
#[path = "../../../drivers/linux-a2000/rm_nonstall.rs"]
mod rm_nonstall;
#[path = "../../../drivers/linux-a2000/rm_fifo.rs"]
mod rm_fifo;
#[path = "../../../drivers/linux-a2000/rm_pte.rs"]
mod rm_pte;
#[path = "../../../drivers/linux-a2000/rm_promote.rs"]
mod rm_promote;
#[path = "../../../drivers/linux-a2000/rm_system.rs"]
mod rm_system;
#[path = "../../../drivers/linux-a2000/rm_query.rs"]
mod rm_query;
#[path = "../../../drivers/linux-a2000/rm_uvm.rs"]
mod rm_uvm;
#[path = "../../../drivers/linux-a2000/rm_import.rs"]
mod rm_import;
