use aluminos_usb::{configuration::Configuration, video::{modes, Encoding}};

#[test]
fn preferred_capture_follows_the_format_default_frame() {
    let mut bytes = include_bytes!("fixtures/xplay-camera-config.bin").to_vec();
    let mut offset = 0;
    while offset < bytes.len() {
        let length = usize::from(bytes[offset]);
        let desc = &mut bytes[offset..offset + length];
        if length == 11 && desc[1..3] == [0x24, 6] {
            desc[6] = 7;
            break;
        }
        offset += length;
    }
    let config = Configuration::parse(&bytes).unwrap();
    let stream = config.interfaces.iter().find(|i| (i.class,i.subclass,i.alternate)==(14,2,0)).unwrap();
    let modes = modes(stream).unwrap();
    let preferred = modes[0];
    assert_eq!((preferred.frame, preferred.width, preferred.height, preferred.interval_100ns),
        (7, 640, 480, 333333));
    assert_eq!(modes.len(), 24);
}

#[test]
fn camera_reports_distinct_uncompressed_and_compressed_modes() {
    let config = Configuration::parse(include_bytes!("fixtures/xplay-camera-config.bin")).unwrap();
    let stream = config.interfaces.iter().find(|i| (i.class,i.subclass,i.alternate)==(14,2,0)).unwrap();
    let modes = modes(stream).unwrap();
    for encoding in [Encoding::Mjpeg, Encoding::Yuy2] {
        assert!(modes.iter().any(|m| (m.encoding,m.width,m.height)==(encoding,1920,1080)));
        assert!(modes.iter().any(|m| (m.encoding,m.width,m.height)==(encoding,640,480)));
    }
}

#[test]
fn video_frames_recover_after_missing_or_oversized_payloads() {
    use aluminos_usb::{Error, video::FrameAssembler};
    let mut frames = FrameAssembler::new(4).unwrap();
    assert_eq!(frames.packet(&[2, 1, 91]), Ok(None));
    assert_eq!(frames.packet(&[2, 3, 92]), Ok(None));
    assert_eq!(frames.packet(&[2, 0, 1, 2]), Ok(None));
    assert_eq!(frames.packet(&[2, 2, 3, 4]), Ok(Some(vec![1, 2, 3, 4])));
    assert_eq!(frames.packet(&[2, 1, 5]), Ok(None));
    frames.packet_lost();
    assert_eq!(frames.packet(&[2, 3, 6]), Ok(None));
    assert_eq!(frames.packet(&[2, 0, 0, 1, 2, 3, 4]), Err(Error::Bounds));
    assert_eq!(frames.packet(&[2, 3, 7]), Ok(Some(vec![7])));
    assert_eq!(frames.packet(&[2, 4]), Err(Error::Descriptor));
    assert_eq!(frames.packet(&[2, 2, 8]), Ok(None));
}

#[test]
fn camera_probe_uses_negotiated_frame_and_payload_limits() {
    use aluminos_usb::{Error, video::{Mode, Probe}};
    let mode = Mode { encoding: Encoding::Mjpeg, format: 3, frame: 5,
                      width: 640, height: 480, interval_100ns: 333333 };
    let mut probe = Probe::request(mode);
    assert_eq!(probe.negotiated(mode), Err(Error::Descriptor));
    probe.0[18..22].copy_from_slice(&400000u32.to_le_bytes());
    probe.0[22..26].copy_from_slice(&1024u32.to_le_bytes());
    assert_eq!(probe.negotiated(mode), Ok((400000, 1024)));
    probe.0[3] = 6;
    assert_eq!(probe.negotiated(mode), Err(Error::Unsupported));
}

#[test]
fn packed_capture_requires_room_for_one_complete_frame_before_commit() {
    let config = Configuration::parse(include_bytes!("fixtures/xplay-camera-config.bin")).unwrap();
    let stream = config.interfaces.iter().find(|i| (i.class,i.subclass,i.alternate)==(14,2,0)).unwrap();
    let mode = modes(stream).unwrap().into_iter().find(|m| m.encoding == Encoding::Yuy2).unwrap();
    let required = u32::from(mode.width) * u32::from(mode.height) * 2;
    for offered in [required - 1, required, required + 1] {
        let mut committed = false;
        let result = aluminos_usb::video::negotiate(&config, stream.number, mode, |setup, bytes| {
            if setup[0] == 0xa1 {
                bytes[18..22].copy_from_slice(&offered.to_le_bytes());
                bytes[22..26].copy_from_slice(&2048u32.to_le_bytes());
            } else if setup[3] == 2 {
                committed = true;
                assert_eq!(bytes[18..22], offered.to_le_bytes());
            }
            Ok(bytes.len())
        });
        assert_eq!(committed, offered >= required);
        if committed {
            assert_eq!(result.unwrap().2, required as usize);
        } else {
            assert_eq!(result, Err(aluminos_usb::Error::Descriptor));
        }
    }
}

#[test]
fn camera_bandwidth_selection_accounts_for_high_bandwidth_transactions() {
    use aluminos_usb::video::alternate;
    let config = Configuration::parse(include_bytes!("fixtures/xplay-camera-config.bin")).unwrap();
    let (small, ep) = alternate(&config, 1, 0x81, 193).unwrap();
    assert_eq!((small,ep.packet),(2,384));
    let (_, ep) = alternate(&config, 1, 0x81, 1500).unwrap();
    assert!(ep.transactions > 1);
    assert!(alternate(&config,1,0x81,3073).is_err());
}

#[test]
fn stream_commits_the_camera_reply_only_after_admitting_bandwidth() {
    let config = Configuration::parse(include_bytes!("fixtures/xplay-camera-config.bin")).unwrap();
    let stream = config.interfaces.iter().find(|i| (i.class,i.subclass,i.alternate)==(14,2,0)).unwrap();
    let mode = modes(stream).unwrap()[0];
    for payload in [384u32, 4096] {
        let mut requests = Vec::new();
        let result = aluminos_usb::video::negotiate(&config, stream.number, mode, |setup, bytes| {
            requests.push((setup[0], setup[1], setup[3]));
            assert_eq!(setup[4], stream.number);
            if setup[0] == 0xa1 {
                bytes[18..22].copy_from_slice(&400000u32.to_le_bytes());
                bytes[22..26].copy_from_slice(&payload.to_le_bytes());
            } else if setup[3] == 2 {
                assert_eq!(bytes[22..26], payload.to_le_bytes());
            }
            Ok(bytes.len())
        });
        if payload == 384 {
            let (setting, _, frame, admitted) = result.unwrap();
            assert_eq!((setting, frame, admitted), (2, 400000, 384));
            assert_eq!(requests, [(0x21,1,1), (0xa1,0x81,1), (0x21,1,2)]);
        } else {
            assert_eq!(result, Err(aluminos_usb::Error::Unsupported));
            assert_eq!(requests.len(), 2);
        }
    }
}

#[test]
fn video_delivery_rejects_incomplete_encoded_frames() {
    use aluminos_usb::video::Mode;
    let mut mode = Mode { encoding: Encoding::Yuy2, format: 1, frame: 1,
                          width: 2, height: 2, interval_100ns: 333333 };
    assert!(mode.complete_frame(&[0; 8]));
    assert!(!mode.complete_frame(&[0; 7]));
    mode.encoding = Encoding::Mjpeg;
    assert!(!mode.complete_frame(&[0xff, 0xd8, 1]));
    assert!(!mode.complete_frame(&[1, 0xff, 0xd9]));
    assert!(mode.complete_frame(&[0xff, 0xd8, 1, 0xff, 0xd9]));
}

#[test]
fn a_ring_gap_can_hide_the_start_of_the_next_frame() {
    use aluminos_usb::video::FrameAssembler;
    let mut frames = FrameAssembler::new(16).unwrap();
    frames.packet(&[2, 0]).unwrap();
    frames.packet(&[2, 1, 10]).unwrap();
    frames.discontinuity();
    assert_eq!(frames.packet(&[2, 2, 11]), Ok(None));
    assert_eq!(frames.packet(&[2, 3, 12]), Ok(Some(vec![12])));
}

#[test]
fn malformed_header_cannot_establish_a_frame_boundary() {
    use aluminos_usb::{Error, video::FrameAssembler};
    for malformed in [&[1][..], &[9, 1]] {
        let mut frames=FrameAssembler::new(16).unwrap();
        frames.packet(&[2, 0]).unwrap();
        assert_eq!(frames.packet(malformed),Err(Error::Descriptor));
        assert_eq!(frames.packet(&[2, 3, 10]),Ok(None));
        assert_eq!(frames.packet(&[2, 2, 11]),Ok(Some(vec![11])));
    }
}


#[test]
fn exposure_priority_follows_stream_terminal_and_extension_chain() {
    let mut raw = include_bytes!("fixtures/xplay-camera-config.bin").to_vec();
    let camera = raw.windows(6).position(|d| d == [18, 0x24, 2, 1, 1, 2]).unwrap();
    let discover = |raw: &[u8]| aluminos_usb::video::exposure_priority(&Configuration::parse(raw).unwrap(), 1);
    assert_eq!(discover(&raw), Some((0, 1)));
    raw[camera + 15] &= !4;
    assert_eq!(discover(&raw), None);
    raw[camera + 15] |= 4;
    let output = raw.windows(6).position(|d| d == [9, 0x24, 3, 5, 1, 1]).unwrap();
    raw[output + 7] = 5;
    assert_eq!(discover(&raw), None);
}
