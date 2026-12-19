use aluminos_win64::derpl_ffi::{api_tables as api, pe_loader as pe, window_desktop as wd};

#[test]
fn edit_handle_lines_selection_scroll_and_undo() {
    let manager = wd::wwd_manager_new();
    let hwnd = wd::wwd_manager_create(
        manager,
        0,
        wd::Create {
            pid: 7,
            tid: 8,
            ..Default::default()
        },
        b"Edit",
        b"",
    )
    .hwnd;
    assert_ne!(hwnd, 0);
    let send = |msg, w, l, src: &[u16], dst: &mut [u16]| {
        wd::wwd_control(manager, hwnd, msg, w, l, wd::Rect::default(), src, dst)
    };
    let text: Vec<_> = (1..=4000)
        .map(|i| format!("Line {i:04}"))
        .collect::<Vec<_>>()
        .join("\r\n")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut line = [0; 9];
    assert_eq!(send(0xbc, 42, 0, &text, &mut []).kind, 1);
    assert_eq!(send(0xbd, 0, 0, &[], &mut []).value, 42);
    assert_eq!(send(0xba, 0, 0, &[], &mut []).value, 4000);
    assert_eq!(send(0xbb, 3999, 0, &[], &mut []).value, 3999 * 11);
    assert_eq!(send(0xc9, 3999 * 11 + 2, 0, &[], &mut []).value, 3999);
    assert_eq!(send(0xc4, 0, 0, &[], &mut line).value, 9);
    assert_eq!(String::from_utf16(&line).unwrap(), "Line 0001");
    send(0xb6, 0, 3999, &[], &mut []);
    assert_eq!(send(0xce, 0, 0, &[], &mut []).value, 3999);
    assert_eq!(send(0x10000, 0, 0, &[], &mut line).value, 9);
    assert_eq!(String::from_utf16(&line).unwrap(), "Line 4000");
    send(0xb1, 0, 11, &[], &mut []);
    assert_eq!(send(0xb0, 0, 0, &[], &mut []).end, 11);
    send(0xc2, 1, 0, &[], &mut []);
    assert_eq!(send(0xba, 0, 0, &[], &mut []).value, 3999);
    assert_eq!(send(0xb8, 0, 0, &[], &mut []).value, 1);
    assert_eq!(send(0xc7, 0, 0, &[], &mut []).value, 1);
    assert_eq!(send(0xba, 0, 0, &[], &mut []).value, 4000);
    wd::wwd_manager_drop(manager);
}

#[test]
fn local_locks_are_process_scoped_and_movable_handles_survive_resize() {
    let call = |op, h, p, n, flags| wd::wwd_local(77, op, h, p, n, flags);
    let h = call(0, 0, 0x1000, 12, 2).handle;
    assert_ne!(h, 0x1000);
    assert_eq!(wd::wwd_local(78, 2, h, 0, 0, 0).address, 0);
    assert_eq!(call(2, h, 0, 0, 0).address, 0x1000);
    assert_eq!(call(2, h, 0, 0, 0).locks, 2);
    assert_eq!(call(3, h, 0, 0, 0).locks, 1);
    assert_eq!(call(3, h, 0, 0, 0).locks, 0);
    assert_eq!(call(4, h, 0x2000, 22, 2).handle, h);
    assert_eq!(call(1, h, 0, 0, 0).bytes, 22);
    assert_eq!(call(5, h, 0, 0, 0).address, 0x2000);
    assert_eq!(call(2, h, 0, 0, 0).address, 0);
    let fixed = call(0, 0, 0x3000, 12, 0);
    assert_eq!(fixed.handle, 0x3000);
    assert_eq!(call(2, fixed.handle, 0, 0, 0).address, 0x3000);
    assert_eq!(call(5, fixed.handle, 0, 0, 0).locks, 0);
}

#[test]
fn unicode_byte_order_masks_and_multibyte_text() {
    let mut flags = 0;
    assert!(api::wat_unicode(b"\xff\xfeA\0B\0", 8, &mut flags));
    assert_eq!(flags, 8);
    assert!(api::wat_unicode(b"A\0B\0\n\0", 0xffff, &mut flags));
    assert!(!api::wat_unicode(b"\xfe\xff\0A\0B", 0xffff, &mut flags));
    assert_ne!(flags & 0x80, 0);
    assert!(!api::wat_unicode(
        "Line 0001: Check — fast".as_bytes(),
        0xffff,
        &mut flags
    ));
    assert!(!api::wat_unicode(b"A\0B", 0xffff, &mut flags));
}

#[test]
fn missing_main_string_resolves_from_pe32_language_image() {
    let mut file = vec![0u8; 768];
    let mut put = |i: usize, n: u32| file[i..i + 4].copy_from_slice(&n.to_le_bytes());
    for (offset, value) in [
        (0, 0x5a4d),
        (60, 64),
        (64, 0x4550),
        (70, 1),
        (84, 224),
        (88, 0x10b),
        (144, 8192),
        (148, 512),
        (180, 16),
        (200, 4096),
        (204, 256),
        (324, 4096),
        (328, 256),
        (332, 512),
        (526, 1),
        (528, 6),
        (532, 0x80000018),
        (550, 1),
        (552, 1),
        (556, 0x80000030),
        (574, 1),
        (576, 1033),
        (580, 72),
        (584, 4192),
        (588, 4),
        (608, 0x00410001),
    ] {
        put(offset, value);
    }
    let mut image = vec![0; pe::wpe_resource_image(&file, &mut [])];
    assert_eq!(image.len(), 8192);
    assert_eq!(pe::wpe_resource_image(&file, &mut image), image.len());
    let root = api::wat_resource_root(&image);
    assert_eq!((root.value, root.aux), (4096, 256));
    let main = [0u8; 32];
    let entry = [&main[..], &image[4096..4352]]
        .into_iter()
        .map(|dir| api::wat_resource(dir, 6, &[], 1, &[]))
        .find(|r| r.error == 0)
        .unwrap();
    assert_eq!(entry.value, 72);
    let start = entry.aux as u32 as usize;
    let leaf = &image[start..start + (entry.aux >> 32) as usize];
    let string = api::wat_string_resource(leaf, 0);
    assert_eq!((string.value, string.aux), (2, 1));
    assert_eq!(leaf[2], b'A');
    assert_eq!(pe::wpe_resource_image(&file[..600], &mut image), 0);
}

#[test]
fn active_worker_can_reopen_its_thread_handle() {
    use aluminos_win64::derpl_ffi::{process_sync as ps, runtime_core as rt};
    let pid = 100;
    assert!(rt::wrc_create(pid, 0));
    assert_eq!(ps::wps_process_create(pid, 0, true).error, 0);
    for tid in [1000, 1001] {
        let start = ps::wps_thread_create(pid, pid, tid, 0, false);
        assert_eq!(start.error, 0);
        assert_eq!(ps::wps_close(pid, start.value).error, 0);
        assert_eq!(rt::wrc_thread_create(pid, tid, 0x420000, false).error, 0);
        let opened = ps::wps_open_thread(pid, tid, 0x1fffff, false);
        assert_eq!(opened.error, 0);
        assert_eq!(
            rt::wrc_handle_bind(pid, opened.value, pid, 4, tid, 0x1fffff, 0).error,
            0
        );
    }
    rt::wrc_reset();
    ps::wps_reset();
}

#[test]
fn status_panes_retain_independent_labels() {
    let manager = wd::wwd_manager_new();
    let hwnd = wd::wwd_manager_create(
        manager,
        0,
        wd::Create {
            pid: 7,
            tid: 8,
            ..Default::default()
        },
        b"msctls_statusbar32",
        b"",
    )
    .hwnd;
    for (pane, caption) in [(2, "UTF-8"), (0, "1"), (1, "100%"), (0, "Line 1")] {
        let units: Vec<_> = caption.encode_utf16().collect();
        let reply = wd::wwd_control(
            manager,
            hwnd,
            0x40b,
            pane,
            0,
            wd::Rect::default(),
            &units,
            &mut [],
        );
        assert_eq!((reply.kind, reply.value), (2, 1));
    }
    let mut line = [0; 64];
    let len = wd::wwd_control(
        manager,
        hwnd,
        0x10002,
        0,
        0,
        wd::Rect::default(),
        &[],
        &mut line,
    )
    .value;
    assert_eq!(
        String::from_utf16(&line[..len as usize]).unwrap(),
        "Line 1      100%      UTF-8"
    );
    wd::wwd_manager_drop(manager);
}

#[test]
fn utf16_bulk_read_is_bounded_and_little_endian() {
    use aluminos_win64::window::read_utf16_bytes;
    let bytes = [65, 0, 0x3d, 0xd8, 0, 0xde, 0xff];
    let read = |p, out: &mut [u8]| {
        assert_eq!(p, 0x10001);
        let Some(src) = bytes.get(..out.len()) else { return false };
        out.copy_from_slice(src);
        true
    };
    assert_eq!(read_utf16_bytes(0, 0, |_, _| panic!()), Some(vec![]));
    assert_eq!(read_utf16_bytes(0x10001, 7, read), Some(vec![65, 0xd83d, 0xde00]));
    assert_eq!(read_utf16_bytes(0x10001, 8, read), None);
    for (p, len) in [(0, 2), (u64::MAX, 2), (0x10001, usize::MAX)] {
        assert_eq!(read_utf16_bytes(p, len, |_, _| panic!()), None);
    }
}
