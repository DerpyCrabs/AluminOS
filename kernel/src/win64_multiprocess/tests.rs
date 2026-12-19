//! Exercise the real DerpL registry and Rust byte queues together. Tests share
//! one session lock because a reset is global to the entire launch group.
use super::*;
use aluminos_win64::pipe_io::Operation;

static SESSION: Mutex<()> = Mutex::new(());
const PIPE: &str = r"\\.\pipe\Steam-Test";

fn session() -> spin::MutexGuard<'static, ()> {
    let lock = SESSION.lock();
    reset_all();
    init_primary(rt::pid(), 0);
    assert!(register_thread(rt::pid(), rt::full_tid()));
    lock
}

fn no_sleep(_: u32) {
    panic!("unexpected blocking call");
}

fn server(mode: u32) -> u64 {
    create_named_pipe(PIPE, rt::pid(), 3, true, mode, 1, 4096, 4096).unwrap()
}

fn client() -> u64 {
    open_named_pipe_client("//?/pipe/steam-test", rt::pid(), 0xc0000000, false).unwrap()
}

fn child(pid: u32) -> u64 {
    register_child(ChildProcessRecord {
        identity: Token::session(1),
        parent: rt::pid(),
        deny_children: false,
        pid,
        image_base: 0,
        peb_va: 0,
        exe_path: String::new(),
        exe_dir: String::new(),
        current_dir: Arc::new(String::from(r"C:\")),
        cmd_line_a: Vec::new(),
        cmd_line_w: Vec::new(),
        env_vars: BTreeMap::new(),
        std_handles: [0; 3],
        exit_event: 0,
        exit_code: STILL_ACTIVE,
        exited: false,
        terminated: false,
    })
    .unwrap()
}

#[test]
fn duplex_frames_disconnect_relisten_and_broken_drain() {
    let _session = session();
    let h = server(7);
    let peer = client();
    assert_eq!(named_pipe_pid(peer, true), Ok(rt::pid()));
    assert_eq!(named_pipe_write(peer, b"first", no_sleep), Some(Ok(5)));
    assert_eq!(named_pipe_write(peer, b"next", no_sleep), Some(Ok(4)));
    let mut dst = [0; 3];
    assert_eq!(named_pipe_peek_message(h, &mut dst), Some(Ok((3, 9, 2))));
    assert_eq!(&dst, b"fir");
    assert_eq!(named_pipe_read(h, &mut dst, no_sleep), Some(Err(234)));
    assert_eq!(named_pipe_read(h, &mut dst, no_sleep), Some(Ok(2)));
    assert_eq!(&dst[..2], b"st");
    assert_eq!(named_pipe_write(h, b"reply", no_sleep), Some(Ok(5)));
    disconnect_named_pipe(h).unwrap();
    assert_eq!(connect_named_pipe(h, 0, no_sleep), Err(536));
    let next = client();
    assert!(named_pipe_close(peer));
    assert_eq!(named_pipe_read(h, &mut dst, no_sleep), Some(Err(232)));
    assert_eq!(named_pipe_peek(next, &mut dst), Some(Ok((0, 0))));
    assert_eq!(named_pipe_write(next, b"end", no_sleep), Some(Ok(3)));
    assert!(named_pipe_close(next));
    assert_eq!(named_pipe_read(h, &mut dst, no_sleep), Some(Ok(3)));
    assert_eq!(&dst, b"end");
    assert_eq!(named_pipe_read(h, &mut dst, no_sleep), Some(Err(109)));
}

#[test]
fn pending_publication_cancel_and_retirement() {
    let _session = session();
    let h = server(6);
    let mut ov = [0u64; 4];
    let over = ov.as_mut_ptr() as u64;
    let mut dst = [7u8; 2];
    let address = dst.as_mut_ptr() as u64;
    assert_eq!(connect_named_pipe(h, over, no_sleep), Err(997));
    let peer = client();
    assert_eq!(io_status_for(h, over), Ok(0));
    assert_eq!(submit_io(h, over, 0x10000, Operation::Read(2)), Err(87));
    assert_eq!(ov, [0; 4]);
    assert_eq!(submit_io(h, over, address, Operation::Read(2)), Err(997));
    assert_eq!(io_status_for(h, over), Err(996));
    assert_eq!(io_status_for(peer, over), Err(1168));
    assert_eq!(io_status_for(peer, 0x10000), Err(1168));
    assert_eq!(
        submit_io(peer, over, 0, Operation::Write(Vec::new())),
        Err(87)
    );
    assert_eq!(ov[0], 0x103);
    assert_eq!(dst, [7; 2]);
    assert_eq!(named_pipe_write(peer, b"xyz", no_sleep), Some(Ok(3)));
    assert_eq!(&dst, b"xy");
    assert_eq!(ov[..2], [0x80000005, 2]);
    assert_eq!(io_status_for(h, over), Err(234));
    assert_eq!(submit_io(h, over, address, Operation::Read(2)), Ok(1));
    assert_eq!(dst[0], b'z');
    assert_eq!(submit_io(h, over, address, Operation::Read(2)), Err(997));
    cancel_io(h, 0, true).unwrap();
    assert_eq!(io_status_for(h, over), Err(995));
    assert_eq!(submit_io(h, over, address, Operation::Read(2)), Err(997));
    retire_pipe_io(rt::full_tid());
    assert_eq!(named_pipe_write(peer, b"ab", no_sleep), Some(Ok(2)));
    assert_eq!(dst[0], b'z');
    assert_eq!(ov[0], 0x103);
    assert_eq!(io_status_for(h, over), Err(1168));
}

#[test]
fn retirement_retries_a_claim_and_stops_on_other_errors() {
    let _session = session();
    let (pid, tid) = (rt::pid(), rt::full_tid());
    let handle = server(0);
    let ticket = derpl_bridge::wpipe_submit_io(derpl_bridge::WpipeRequest {
        pid,
        tid,
        handle,
        over: 0x10000,
        op: 1,
        length: 0,
        event: 0,
    })
    .unwrap();
    assert_eq!(derpl_bridge::wpipe_cancel_io(pid, handle, 0x10000, tid), 0);
    assert_eq!(derpl_bridge::wpipe_claim(ticket).ticket, ticket);
    let mut attempts = 0;
    pipes::with_retirement(|_| {
        attempts += 1;
        if attempts == 2 {
            assert!(derpl_bridge::wpipe_ack(ticket));
        }
        assert!(attempts <= 2);
        pipes::status(derpl_bridge::wpipe_retire_pipe_io(tid).error)
    })
    .unwrap();
    assert_eq!(attempts, 2);
    assert_eq!(io_status_for(handle, 0x10000), Err(1168));
    assert_eq!(
        stop(1, false, || derpl_bridge::wpipe_mark_child_exited(0, 1)),
        None
    );
    assert!(pipes::GATE.try_lock().is_some());
    assert!(PROCESSES.try_lock().is_some());
}

#[test]
fn standalone_reset_unprotects_handles_and_reports_stale_aliases() {
    let _session = session();
    let handle = server(0);
    pipe_flags(handle, 2, 2).unwrap();
    assert!(!named_pipe_close(handle));
    reset_named_pipes().unwrap();
    assert!(!is_named_pipe_handle(handle));
    let stale = server(0);
    assert_eq!(derpl_bridge::wpipe_close_pipe(rt::pid(), stale), 0);
    assert_eq!(reset_named_pipes(), Err(6));
    reset_all();
}

#[test]
fn byte_stream_partial_write_uses_snapshot_offset_and_transact_publishes_once() {
    let _session = session();
    let h = server(0);
    let peer = client();
    let mut ov = [0u64; 4];
    let over = ov.as_mut_ptr() as u64;
    let mut data = alloc::vec![3u8;4100];
    data[4096..].copy_from_slice(b"tail");
    assert_eq!(submit_io(h, over, 0, Operation::Write(data)), Err(997));
    let mut dst = [0; 4096];
    assert_eq!(named_pipe_read(peer, &mut dst, no_sleep), Some(Ok(4096)));
    assert!(dst.iter().all(|&b| b == 3));
    assert_eq!(io_status_for(h, over), Ok(4100));
    assert_eq!(named_pipe_read(peer, &mut dst, no_sleep), Some(Ok(4)));
    assert_eq!(&dst[..4], b"tail");
    let input = *b"ping";
    let mut output = [0u8; 4];
    assert_eq!(
        transact_named_pipe(
            peer,
            input.as_ptr() as u64,
            4,
            output.as_mut_ptr() as u64,
            4,
            0,
            over
        ),
        0
    );
    assert_eq!(io_status_for(peer, over), Err(996));
    assert_eq!(named_pipe_read(h, &mut dst, no_sleep), Some(Ok(4)));
    assert_eq!(&dst[..4], b"ping");
    assert_eq!(named_pipe_write(h, b"pong", no_sleep), Some(Ok(4)));
    assert_eq!(io_status_for(peer, over), Ok(4));
    assert_eq!(&output, b"pong");
}

#[test]
fn inherited_alias_survives_parent_close_and_child_is_reaped_after_last_reference() {
    let _session = session();
    let pid = 0xfd000009;
    let process = child(pid);
    let h = server(0);
    inherit_pipes(rt::pid(), pid, Some(&[h])).unwrap();
    assert!(named_pipe_close(h));
    let peer = client();
    assert_eq!(named_pipe_write(peer, b"ok", no_sleep), Some(Ok(2)));
    let alias = duplicate_pipe_handles(process, h, u64::MAX, 0, false, 2).unwrap();
    let mut dst = [0; 2];
    assert_eq!(named_pipe_read(alias, &mut dst, no_sleep), Some(Ok(2)));
    assert_eq!(&dst, b"ok");
    assert_eq!(
        duplicate_pipe_handles(u64::MAX, alias, 0, 0, false, 3),
        Err(6)
    );
    assert!(!is_named_pipe_handle(alias));
    assert!(register_thread(pid, 123));
    assert!(!register_thread(pid, 123));
    assert!(terminate_process_handle(process, 42).is_some());
    assert!(thread_cancelled(123));
    assert!(!thread_cancelled(rt::full_tid()));
    assert!(terminate_process_handle(process, 99).is_none());
    assert_eq!(retire_thread(123), Some((pid, 0)));
    finish_child_cleanup(pid);
    assert_eq!(get_exit_code(process), Some(42));
    assert!(close_process_handle(process));
    assert!(!is_child_pid(pid));
    assert_eq!(named_pipe_read(peer, &mut dst, no_sleep), Some(Err(109)));
}

#[test]
fn exhausted_lease_table_preserves_listener_and_allows_retry() {
    let _session = session();
    let h = server(0);
    let mut last = 0;
    for _ in 1..2048 {
        last = duplicate_pipe(rt::pid(), h, Some(rt::pid()), 0, false, 2).unwrap();
    }
    assert_eq!(open_named_pipe_client(PIPE, rt::pid(), 0, false), Err(8));
    assert_eq!(wait_named_pipe(PIPE, 1, || 0, no_sleep), Ok(()));
    assert!(named_pipe_close(last));
    assert!(is_named_pipe_handle(client()));
    reset_all();
}

#[test]
fn write_only_alias_cannot_peek_or_send_half_a_transaction() {
    let _session = session();
    let h = server(7);
    let peer = open_named_pipe_client(PIPE, rt::pid(), 0x40000000, false).unwrap();
    assert_eq!(named_pipe_write(h, b"private", no_sleep), Some(Ok(7)));
    let mut dst = [7u8; 2];
    let mut count = 2u32;
    assert_eq!(named_pipe_peek(peer, &mut dst), Some(Err(5)));
    let input = *b"hi";
    assert_eq!(
        transact_named_pipe(
            peer,
            input.as_ptr() as u64,
            2,
            dst.as_mut_ptr() as u64,
            2,
            &mut count as *mut u32 as u64,
            0
        ),
        0
    );
    assert_eq!(dst, [7; 2]);
    assert_eq!(named_pipe_peek(h, &mut dst), Some(Ok((0, 0))));
}

#[test]
fn partial_inheritance_rolls_back_before_exposing_child() {
    let _session = session();
    let pid = 0xfd000010;
    let process = child(pid);
    let h = server(0);
    let second = duplicate_pipe(rt::pid(), h, Some(rt::pid()), 0, true, 2).unwrap();
    // Exactly one free lease for two selected handles.
    for _ in 2..2047 {
        duplicate_pipe(rt::pid(), h, Some(rt::pid()), 0, false, 2).unwrap();
    }
    assert_eq!(inherit_pipes(rt::pid(), pid, Some(&[h, second])), Err(8));
    assert_eq!(get_exit_code(process), Some(1));
    assert!(close_process_handle(process));
    assert!(!is_child_pid(pid));
    assert!(is_named_pipe_handle(client()));
    reset_all();
}

#[test]
fn child_current_dir_is_isolated_per_process() {
    let _session = session();
    let pid_a = 0xfd000021;
    let pid_b = 0xfd000022;
    let ha = child(pid_a);
    let hb = child(pid_b);
    assert_eq!(child_current_dir(pid_a).as_deref().map(String::as_str), Some(r"C:\"));
    assert!(set_child_current_dir(pid_a, String::from(r"C:\games\drg")));
    assert!(set_child_current_dir(pid_b, String::from(r"C:\games\talos")));
    assert_eq!(child_current_dir(pid_a).as_deref().map(String::as_str), Some(r"C:\games\drg"));
    assert_eq!(child_current_dir(pid_b).as_deref().map(String::as_str), Some(r"C:\games\talos"));
    assert_eq!(child_current_dir(rt::pid()), None);
    assert!(!set_child_current_dir(rt::pid(), String::from(r"C:\other")));
    assert!(close_process_handle(ha));
    assert!(close_process_handle(hb));
    reset_all();
}
