use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use std::fs::{self, File};
use std::io::{IoSlice, IoSliceMut, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Stdio};

mod api {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/bindings.rs"));
}
use api::*;

const KEYMAP: &[u8] = b"xkb_keymap { xkb_keycodes { include \"evdev+aliases(qwerty)\" }; xkb_types { include \"complete\" }; xkb_compatibility { include \"complete\" }; xkb_symbols { include \"pc+us+inet(evdev)\" }; };\0";
const BASE: u32 = 6;
const SURFACE: u32 = 9;
const WIDTH: usize = 160;
const HEIGHT: usize = 96;

fn handle(file: &File) -> u64 {
    file.as_raw_fd() as u64
}

fn flush(h: u64, mut socket: &UnixStream, keymap: &File) {
    let mut event = [0; 65536];
    let mut bytes = Vec::new();
    let mut rights = [0; 2];
    loop {
        let n = wls_read(h, &mut event, &mut rights);
        if n == 0 {
            break;
        }
        if rights[0] != 0 {
            assert_eq!(rights, [handle(keymap), 0]);
            socket.write_all(&bytes).unwrap();
            bytes.clear();
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = SendAncillaryBuffer::new(&mut space);
            let fds = [keymap.as_fd()];
            assert!(control.push(SendAncillaryMessage::ScmRights(&fds)));
            let sent = sendmsg(
                socket,
                &[IoSlice::new(&event[..n])],
                &mut control,
                SendFlags::NOSIGNAL,
            )
            .unwrap();
            assert!(sent > 0);
            bytes.extend_from_slice(&event[sent..n]);
        } else {
            bytes.extend_from_slice(&event[..n]);
        }
    }
    socket.write_all(&bytes).unwrap();
}

fn feed(h: u64, socket: &UnixStream, pool: &mut Option<File>) -> bool {
    // Split headers and payloads, including the FD-bearing request.
    let mut bytes = [0; 13];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let msg = recvmsg(
        socket,
        &mut [IoSliceMut::new(&mut bytes)],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )
    .unwrap();
    assert!(!msg.flags.contains(ReturnFlags::CTRUNC));
    if msg.bytes == 0 {
        return false;
    }
    let mut rights = vec![];
    for c in control.drain() {
        let RecvAncillaryMessage::ScmRights(fds) = c else {
            panic!("unexpected ancillary data")
        };
        for fd in fds {
            let file = File::from(fd);
            let name = fs::read_link(format!("/proc/self/fd/{}", handle(&file))).unwrap();
            assert_eq!(name.to_str().unwrap(), "/memfd:wl-shm (deleted)");
            rights.extend([handle(&file), file.metadata().unwrap().len()]);
            assert!(pool.replace(file).is_none());
        }
    }
    assert_eq!(wls_feed(h, &bytes[..msg.bytes], &rights), 1);
    assert!(!wls_failed(h));
    true
}

fn verify_image(h: u64, r: &[u64; 40], file: &File) {
    assert_ne!(r[12], 0);
    assert_eq!(
        &r[13..19],
        &[
            handle(file),
            0,
            WIDTH as u64,
            HEIGHT as u64,
            (WIDTH * 4) as u64,
            0
        ]
    );
    assert_eq!((r[5], r[34], r[36]), (1, 1, 1));
    assert_ne!(r[33], 0);
    let mut rect = [0; 6];
    assert!(wls_rect(h, r[0], 0, &mut rect));
    assert_eq!(rect, [0, 0, 0, 0, WIDTH as u64, HEIGHT as u64]);
    for (app, label) in [
        (false, "AluminOS Wayland Test"),
        (true, "aluminos.wayland.test"),
    ] {
        let mut text = [0; 64];
        let n = wls_label(h, r[0], app, &mut text);
        assert_eq!(&text[..n], label.as_bytes());
    }
    let mut pixels = vec![0; WIDTH * HEIGHT * 4];
    assert_eq!(file.metadata().unwrap().len(), pixels.len() as u64);
    file.read_exact_at(&mut pixels, r[14]).unwrap();
    for (i, pixel) in pixels.chunks_exact(4).enumerate() {
        let (x, y) = (i % WIDTH, i / WIDTH);
        let blue = if x / 16 % 2 == (y / 16) % 2 { 32 } else { 240 };
        assert_eq!(pixel, [blue, (2 * y) as u8, x as u8, 255], "at {x},{y}");
    }
    println!("image.ok {WIDTH}x{HEIGHT} BGRA, labels and damage");
}

fn inject(h: u64) -> (u32, u32) {
    let ping = wls_ping(h, BASE);
    assert_ne!(ping, 0);
    assert_ne!(wls_focus(h, SURFACE, &[]), 0);
    for (op, time, a, b) in [
        (0, 0, 256, 512),
        (2, 101, 768, 1024),
        (3, 102, 272, 1),
        (4, 103, 0, 128),
    ] {
        assert_ne!(wls_pointer(h, op, SURFACE, time, a, b), 0);
    }
    assert_ne!(wls_key(h, 104, 30, 1), 0);
    assert_ne!(wls_modifiers(h, 1, 0, 0, 0), 0);
    let serial = wls_configure(h, SURFACE, 640, 480, 8);
    assert_ne!(serial, 0);
    (ping, serial)
}

fn run(oneshot: bool) {
    let mut keymap =
        File::from(memfd_create("xkb", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING).unwrap());
    keymap.write_all(KEYMAP).unwrap();
    fcntl_add_seals(
        &keymap,
        SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
    )
    .unwrap();
    let server = wls_create(1024, 768, 1, handle(&keymap), KEYMAP.len() as u32);
    assert_ne!(server, 0);
    let name = format!("wayland-{}", std::process::id());
    let listener = UnixListener::bind(&name).unwrap();
    let mut command = Command::new("./client");
    if oneshot {
        command.arg("--oneshot");
    }
    let child = command
        .env("XDG_RUNTIME_DIR", std::env::current_dir().unwrap())
        .env("WAYLAND_DISPLAY", &name)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (socket, _) = listener.accept().unwrap();
    fs::remove_file(name).unwrap();
    let h = wls_connect(server);
    assert_ne!(h, 0);
    let mut pool = None;
    let mut commits = 0;
    let (mut ping, mut serial, mut pong_check) = (0, 0, 0);
    let mut r = [0; 40];
    while feed(h, &socket, &mut pool) {
        while wls_next(h, 0, &mut r) != 0 {
            assert_eq!((r[3], r[4], r[6]), (SURFACE as u64, 0, 1));
            match commits {
                0 => assert_eq!((r[5], r[13], r[34]), (0, 0, 0)),
                1 => verify_image(h, &r, pool.as_ref().unwrap()),
                2 if !oneshot => assert_eq!((r[32], r[33]), (8, serial as u64)),
                _ => panic!("unexpected commit"),
            }
            assert!(wls_present(h, r[0], 100));
            commits += 1;
            if commits == 2 && !oneshot {
                (ping, serial) = inject(h);
            } else if commits == 3 {
                // A pending ping would return the same serial.
                pong_check = wls_ping(h, BASE);
                assert_ne!(pong_check, 0);
                assert_ne!(pong_check, ping);
                assert!(wls_close(h, SURFACE));
            }
        }
        flush(h, &socket, &keymap);
        // The client may close with wl_display.delete_id still unread.
        if oneshot && commits == 2 {
            break;
        }
    }
    let output = child.wait_with_output().unwrap();
    let log = String::from_utf8(output.stdout).unwrap();
    print!("{log}");
    assert!(output.status.success());
    assert_eq!(commits, if oneshot { 2 } else { 3 });
    let seen = |line: &str| assert!(log.lines().any(|s| s == line), "missing {line}");
    for line in [
        "bound wl_compositor",
        "bound wl_shm",
        "bound xdg_wm_base",
        "bound wl_seat",
        "bound wl_output",
        "toplevel.configure 0 0 0",
        "surface.enter 8",
        "frame.done 100",
    ] {
        seen(line);
    }
    seen(&format!("keyboard.keymap xkb_v1 {}", KEYMAP.len()));
    if !oneshot {
        for line in [
            "keyboard.enter 9 0",
            "keyboard.modifiers 0 0 0 0",
            "pointer.enter 9 256 512",
            "pointer.motion 101 768 1024",
            "pointer.button 102 272 1",
            "pointer.axis 103 0 128",
            "keyboard.key 104 30 1",
            "keyboard.modifiers 1 0 0 0",
            "toplevel.configure 640 480 4",
            "toplevel.close",
        ] {
            seen(line);
        }
        seen(&format!("wm.pong {ping}"));
        seen(&format!("wm.pong {pong_check}"));
        seen(&format!("surface.ack {serial}"));
    }
    let mut returned = [0; 1];
    assert_eq!(wls_disconnect(h, &mut returned), 1);
    assert_eq!(returned[0], handle(pool.as_ref().unwrap()));
    drop(pool);
    assert_eq!(wls_destroy(server, &mut returned), 0);
    assert_eq!(wls_connect(server), 0);
}

fn main() {
    let count = || fs::read_dir("/proc/self/fd").unwrap().count();
    for oneshot in [false, true] {
        let baseline = count();
        run(oneshot);
        assert_eq!(count(), baseline);
        println!("PASS oneshot={oneshot} fd_leaks=0");
    }
}
