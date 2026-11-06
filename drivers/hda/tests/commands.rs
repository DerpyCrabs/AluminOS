use aluminos_hda::{Command, Commands, Error, Event, Responses};

#[test]
fn command_formats_preserve_codec_node_and_payload() {
    assert_eq!(Command::parameter(2, 4, 9).unwrap().word(), 0x204f0009);
    assert_eq!(Command::verb16(0, 3, 2, 0x11).unwrap().word(), 0x00320011);
    assert_eq!(Command::verb8(14, 255, 0x707, 0x40).unwrap().word(), 0xeff70740);
    assert_eq!(Command::parameter(15, 0, 0), Err(Error::Address));
    assert_eq!(Command::new(0, 0, 1 << 20), Err(Error::Verb));
    assert_eq!(Command::verb8(0, 0, 0x1000, 0), Err(Error::Verb));
    assert_eq!(Command::verb16(0, 0, 16, 0), Err(Error::Verb));
}

#[test]
fn unsolicited_events_do_not_complete_or_replace_pending_requests() {
    let mut ring = Commands::after_reset(16).unwrap();
    let command = Command::parameter(2, 0, 0).unwrap();
    assert_eq!(ring.submit(0, command).unwrap().0, 1);
    assert_eq!(ring.response(123, 0x13), Ok(Event::Unsolicited { codec: 3, response: 123 }));
    assert_eq!(ring.submit(1, command), Err(Error::Busy));
    assert_eq!(ring.response(0x10de009f, 2), Ok(Event::Reply(0x10de009f)));
    assert_eq!(ring.submit(1, command).unwrap().0, 2);
}

#[test]
fn mismatch_duplicate_timeout_and_corrupt_pointer_require_hardware_reset() {
    for bad in [1, 15, 0x20] {
        let mut ring = Commands::after_reset(256).unwrap();
        let command = Command::parameter(0, 0, 0).unwrap();
        ring.submit(0, command).unwrap();
        assert_eq!(ring.response(0, bad), Err(Error::Response));
        assert_eq!(ring.submit(1, command), Err(Error::Failed));
        assert_eq!(ring.response(0, 0), Err(Error::Failed));
    }
    let mut ring = Commands::after_reset(2).unwrap();
    assert_eq!(ring.response(0, 0), Err(Error::Response));
    let mut ring = Commands::after_reset(2).unwrap();
    ring.fail();
    assert_eq!(ring.submit(0, Command::parameter(0, 0, 0).unwrap()), Err(Error::Failed));
    let mut ring = Commands::after_reset(2).unwrap();
    assert_eq!(ring.submit(2, Command::parameter(0, 0, 0).unwrap()), Err(Error::Pointer));
}

#[test]
fn all_ring_sizes_wrap_without_overwriting_unconsumed_commands() {
    for size in [2, 16, 256] {
        let mut commands = Commands::after_reset(size).unwrap();
        let mut responses = Responses::after_reset(size).unwrap();
        let command = Command::parameter(0, 0, 0).unwrap();
        let mut pointer = 0;
        for n in 0..1024 {
            let next = (pointer + 1) % size;
            assert_eq!(commands.submit(next, command), Err(Error::Busy));
            assert_eq!(commands.submit(pointer, command).unwrap().0, next);
            assert_eq!(responses.next(next, false), Ok(Some(next)));
            assert_eq!(responses.next(next, false), Ok(None));
            assert_eq!(commands.response(n, 0), Ok(Event::Reply(n)));
            pointer = next;
        }
        assert_eq!(responses.next(pointer, true), Err(Error::Response));
        assert_eq!(responses.next(pointer, false), Err(Error::Failed));
    }
    assert!(Commands::after_reset(128).is_err());
    assert!(Responses::after_reset(0).is_err());
}
