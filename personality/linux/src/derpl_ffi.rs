#[expect(unsafe_code)]
pub mod proc_threads {
    include!(concat!(env!("OUT_DIR"), "/linux_proc_threads_ffi.rs"));
}

#[expect(unsafe_code)]
pub mod fd_io {
    include!(concat!(env!("OUT_DIR"), "/linux_fd_io_ffi.rs"));
}

#[expect(unsafe_code)]
pub mod net_sockets {
    include!(concat!(env!("OUT_DIR"), "/linux_net_sockets_ffi.rs"));
}

#[expect(unsafe_code)]
pub mod vm_space {
    include!(concat!(env!("OUT_DIR"), "/linux_vm_space_ffi.rs"));
}

#[expect(unsafe_code)]
pub mod vulkan {
    include!(concat!(env!("OUT_DIR"), "/linux_vulkan_ffi.rs"));
}

#[expect(unsafe_code)]
pub mod runtime_core {
    include!(concat!(env!("OUT_DIR"), "/linux_runtime_core_ffi.rs"));

    impl LrcProc {
        pub fn set_descriptor(&mut self, number: i32, offset: u64, flags: u32) {
            self.fd = number;
            self.offset = offset;
            self.flags = flags;
        }
    }
}

#[expect(unsafe_code)]
pub mod audio {
    include!(concat!(env!("OUT_DIR"), "/linux_audio_ffi.rs"));
}

#[cfg(test)]
mod tests {
    use super::{fd_io, net_sockets, proc_threads, vm_space};
    use crate::abi;

    #[test]
    fn lpt_launch_resolves_stack_owner() {
        let pid = proc_threads::lpt_launch(22, 0x100_0000, 0x1_0000, 0x2_0000, 88, 1);
        let owner = proc_threads::lpt_lookup(0, 0x1_ff00, 0);
        proc_threads::lpt_shutdown();
        assert!(pid > 0);
        assert_eq!(owner, pid as u64);
        assert_eq!(proc_threads::lpt_lookup(0, 0x1_ff00, 0), 0);
    }

    #[test]
    fn lfd_dup_survives_close_on_exec() {
        const PID: i32 = 91_002;
        assert_eq!(fd_io::lfd_create(PID, 8, false), 0);
        assert_eq!(fd_io::lfd_memfd_create(PID, 1), 0);
        assert_eq!(fd_io::lfd_dup(PID, 0), 1);
        assert_eq!(fd_io::lfd_exec(PID), 0);
        assert_eq!(fd_io::lfd_close(PID, 0), abi::EBADF);
        assert_eq!(fd_io::lfd_close(PID, 1), 0);
        assert_eq!(fd_io::lfd_exit(PID), 0);
    }

    #[test]
    fn lns_socketpair_transfers_bytes() {
        let who = net_sockets::Cred {
            pid: 91_003,
            ..Default::default()
        };
        let mut pair = [0; 2];
        assert_eq!(
            net_sockets::lns_socketpair(abi::AF_UNIX, abi::SOCK_STREAM, who, &mut pair),
            0
        );
        let mut data = [0; 4];
        assert_eq!(net_sockets::lns_send(pair[0], b"ping"), 4);
        assert_eq!(net_sockets::lns_recv(pair[1], 0, &mut data), 4);
        assert_eq!(&data, b"ping");
        assert_eq!(net_sockets::lns_close(pair[0]), 0);
        assert_eq!(net_sockets::lns_close(pair[1]), 0);
    }

    #[test]
    fn lvm_destroy_returns_mapped_reservation() {
        const PID: u64 = 91_004;
        let bounds = vm_space::LvmBounds {
            low: 4096,
            high: 0x8000_0000,
            ..Default::default()
        };
        let map = vm_space::LvmMap {
            addr: 0x40_0000,
            len: 4096,
            id: 17,
            prot: abi::PROT_READ | abi::PROT_WRITE,
            flags: abi::MAP_PRIVATE | abi::MAP_ANONYMOUS | abi::MAP_FIXED,
            ..Default::default()
        };
        assert_eq!(vm_space::lvm_create(PID, bounds, 1), 0);
        assert_eq!(vm_space::lvm_mmap(PID, map), map.addr as i64);
        assert_eq!(vm_space::lvm_finish(PID, true), 0);
        assert_eq!(vm_space::lvm_count(PID), 1);
        let mut ids = [0];
        assert_eq!(vm_space::lvm_destroy(PID, 0, &mut ids), 1);
        assert_eq!(ids, [map.id]);
        assert_eq!(vm_space::lvm_count(PID), abi::ESRCH);
    }

    #[test]
    fn runtime_dispatch_proc_and_initial_stack() {
        use super::runtime_core::*;
        for (machine, read) in [(62, 0), (183, 63)] {
            let op = lrc_dispatch(machine, read);
            assert_eq!(op.nr, abi::SYS_READ as i64);
            assert_eq!(op.audit_arch, 0xc0000000 | machine);
            let mut state = [0; 45];
            assert_eq!(lrc_credentials(&mut state, 1000, 1000), 0);
            let ctx = LrcProc {
                pid: 99,
                cpus: 2,
                machine,
                ..Default::default()
            };
            let mut b = [0; 1024];
            let n = lrc_virtual(b"/proc/self/status", ctx, &state, b"", &[], &mut b);
            assert!(n > 0);
            assert!(
                core::str::from_utf8(&b[..n as usize])
                    .unwrap()
                    .contains("Pid:\t99")
            );
            let exec = LrcExec {
                top: 0x100000,
                machine,
                vdso: 0x3000,
                ..Default::default()
            };
            let mut layout = [0; 4];
            let len = lrc_stack(
                exec,
                b"x\0",
                b"A=b\0",
                b"/bin/x",
                &[6; 16],
                &mut b,
                &mut layout,
            );
            assert!(len > 0);
            assert_eq!(layout[0] + len as u64, exec.top);
            assert_eq!(layout[1], 40);
            assert_eq!(&b[40..48], &33u64.to_le_bytes());
            assert_eq!(&b[48..56], &exec.vdso.to_le_bytes());
        }
    }

    #[test]
    fn runtime_filters_and_directory_access() {
        use super::runtime_core::*;
        let mut filters = [0; 64];
        let deny = [6, 0, 0, 0, 13, 0, 5, 0];
        assert_eq!(
            lrc_seccomp_install(&mut filters, 1, 0, false, &deny),
            abi::EACCES
        );
        assert_eq!(lrc_seccomp_install(&mut filters, 1, 0, true, &deny), 0);
        let mut value = [0];
        let action = lrc_seccomp_check(&filters, 0xc000003e, 0, 0, &[0; 6]);
        assert_eq!(lrc_seccomp_action(action, &mut value), 1);
        assert_eq!(value[0] as i64, abi::EACCES);
        let mut rules = [0; 5];
        let mut domain = [0; 6];
        assert_eq!(lrc_ruleset(&6u64.to_le_bytes(), 0, &mut rules), 0);
        assert_eq!(lrc_add_rule(&mut rules, 1, 0, 2, 9, true, 4), 0);
        assert_eq!(lrc_restrict_self(&mut domain, &rules, 0, true), 0);
        assert_eq!(lrc_fs_access(&domain, 4, &[2, 10, 2, 9]), 0);
        assert_eq!(lrc_fs_access(&domain, 2, &[2, 10, 2, 9]), abi::EACCES);
        assert_eq!(lrc_fs_access(&domain, 4, &[2, 11]), abi::EACCES);
    }

    fn pcm_stream() -> u32 {
        use super::audio::*;
        let id = laud_open(b"/dev/snd/pcmC0D0p", 1000) as u32;
        let mut hw = [0; 608];
        let mut word = |i: usize, v: u32| hw[i..i + 4].copy_from_slice(&v.to_le_bytes());
        word(4, 8);
        word(36, 4);
        word(68, 1);
        for i in 0..12 {
            word(264 + 12 * i, u32::MAX);
        }
        for i in [0, 4] {
            word(284 + i, 2);
            word(296 + i, 48000);
            word(320 + i, 2);
            word(368 + i, 8);
        }
        for op in [0xc2604110, 0xc2604111] {
            assert_eq!(laud_ioctl(id, op, 0, &mut hw, &mut [], 0), 0);
        }
        let mut sw = [0; 136];
        sw[4] = 1;
        sw[16] = 1;
        sw[32] = 1;
        assert_eq!(laud_ioctl(id, 0xc0884113, 0, &mut sw, &mut [], 0), 0);
        assert_eq!(laud_ioctl(id, 0x4140, 0, &mut [], &mut [], 0), 0);
        assert_eq!(laud_poll(id, 0), 4);
        id
    }

    fn command<const N: usize>(cmd: u8) -> [u8; N] {
        let mut b = [0; N];
        b[..4].copy_from_slice(&((N - 20) as u32).to_be_bytes());
        b[4..8].fill(255);
        b[20..30].copy_from_slice(&[76, 0, 0, 0, cmd, 76, 0, 0, 0, 77]);
        b
    }

    #[test]
    fn alsa_and_pulse_mix_and_release_channels() {
        use super::audio::*;
        let pcm = pcm_stream();
        assert_eq!(laud_io(pcm, false, &mut [1, 0, 255, 255, 2, 0, 3, 0], 0), 8);
        let path = b"/run/user/0/pulse/native";
        assert_eq!(laud_open(path, 1000), abi::EACCES as i32);
        let client = laud_open(path, 0) as u32;
        let mut auth = command::<296>(8);
        auth[30..40].copy_from_slice(&[76, 192, 0, 0, 35, 120, 0, 0, 1, 0]);
        let mut reply = [0; 128];
        assert_eq!(laud_pulse_size(&auth[..19]), 0);
        assert_eq!(laud_pulse_size(&auth[..20]), 296);
        assert_eq!(laud_pulse_packet(client, &auth, &mut reply, 0), 35);
        assert_eq!(reply[24], 2);
        let mut create = command::<94>(3);
        create[30..41].copy_from_slice(&[97, 3, 2, 0, 0, 187, 128, 109, 2, 1, 2]);
        for (i, v) in [(41, u32::MAX), (47, 8), (53, 8), (58, 0), (63, 4), (68, 0)] {
            create[i] = 76;
            create[i + 1..i + 5].copy_from_slice(&v.to_be_bytes());
        }
        create[46] = 78;
        create[52] = 48;
        create[73..83].copy_from_slice(&[118, 2, 0, 1, 0, 0, 0, 1, 0, 0]);
        create[83..92].fill(48);
        create[92..].copy_from_slice(&[80, 78]);
        assert_eq!(laud_pulse_packet(client, &create, &mut reply, 0), 100);
        let mut pcm_data = [0; 28];
        pcm_data[3] = 8;
        pcm_data[4..8].copy_from_slice(&reply[31..35]);
        pcm_data[20..].copy_from_slice(&[80, 0, 12, 0, 16, 0, 0, 0]);
        assert_eq!(laud_pulse_packet(client, &pcm_data, &mut reply, 0), 0);
        assert!(laud_pending());
        let mut mixed = [0; 4];
        assert_eq!(laud_mix_frames(&mut mixed, 2), 2);
        assert_eq!(mixed, [81, 11, 18, 3]);
        assert_eq!(laud_pulse_event(client, &mut reply), 40);
        assert_eq!(laud_close(client), 0);
        assert_eq!(laud_close(pcm), 0);
        assert!(!laud_pending());
    }
}
