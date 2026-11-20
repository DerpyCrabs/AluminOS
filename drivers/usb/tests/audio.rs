use aluminos_usb::{audio::Profile,configuration::Configuration,Error};
#[path="support/audio_config.rs"] mod audio_config;
use audio_config::config;
fn parse(b:&[u8])->Result<Profile,Error>{Profile::parse(&Configuration::parse(b)?,3,1)}
fn find(b:&[u8],prefix:&[u8])->usize{b.windows(prefix.len()).position(|w|w==prefix).unwrap()}
#[test]fn synchronous_pcm_profiles_bind_terminal_graph_and_control_packets(){
 for channels in [2,6,8]{let b=config(channels);let p=parse(&b).unwrap();assert_eq!((p.channels,p.sample_rate,p.endpoint.packet),(channels,48000,u16::from(channels)*96));
 assert_eq!(p.select(true),[1,11,1,0,7,0,0,0]);assert_eq!(p.select(false),[1,11,0,0,7,0,0,0]);
 assert_eq!(p.mute(),Ok([0x21,1,0,1,3,2,1,0]));for ch in 1..=channels{assert_eq!(p.volume(ch),Ok([0x21,1,ch,2,3,2,2,0]));}
 assert_eq!(p.volume(0),Err(Error::Unsupported));assert_eq!(p.volume(channels+1),Err(Error::Unsupported));}
}
#[test]fn malformed_routes_lengths_and_packet_capacity_are_rejected(){
 let original=config(2);
 for (prefix,offset,value) in [(vec![9,0x24,1],5,44),(vec![12,0x24,2],3,0),(vec![13,0x24,6],4,9),(vec![9,0x24,3],3,5),(vec![9,0x24,3],7,5),(vec![7,0x24,1],3,9),(vec![9,5],4,190),(vec![7,0x25,1],3,2)]{
  let mut b=original.clone();let at=find(&b,&prefix);b[at+offset]=value;assert!(parse(&b).is_err(),"{prefix:?} offset={offset}");
 }
}
#[test]fn unsupported_clock_formats_feedback_and_channel_controls_are_rejected(){
 let original=config(2);
 for (prefix,offset,value) in [(vec![11,0x24,2],4,8),(vec![11,0x24,2],5,3),(vec![11,0x24,2],6,24),(vec![11,0x24,2],8,0),(vec![9,5],2,0x81),(vec![9,5],3,5),(vec![9,5],6,2),(vec![9,5],7,1),(vec![9,5],8,0x82)]{
  let mut b=original.clone();let at=find(&b,&prefix);b[at+offset]=value;assert!(parse(&b).is_err(),"{prefix:?} offset={offset}");
 }
 let mut b=original;let at=find(&b,&[13,0x24,6]);b[at+6]=0;b[at+8]=0;let p=parse(&b).unwrap();assert_eq!(p.mute(),Err(Error::Unsupported));assert_eq!(p.volume(1),Err(Error::Unsupported));
}
#[test]fn duplicate_class_descriptors_and_truncated_buffers_are_rejected(){
 let mut b=config(2);let at=find(&b,&[7,0x24,1]);let extra=b[at..at+7].to_vec();b.splice(at..at,extra);let n=(b.len() as u16).to_le_bytes();b[2..4].copy_from_slice(&n);assert_eq!(parse(&b),Err(Error::Descriptor));
 let original=config(2);for n in 0..original.len(){assert!(parse(&original[..n]).is_err());}
 for at in 0..original.len(){for value in [0,1,255]{let mut b=original.clone();b[at]=value;let _=parse(&b);}}
}
#[test]fn qemu_multichannel_inconsistent_ac_total_requires_explicit_quirk(){
 let mut b=config(8);let at=find(&b,&[9,0x24,1]);assert_eq!(b[at+5],55);b[at+5]=56;assert_eq!(parse(&b),Err(Error::Descriptor));
}

#[test]
fn pcm_playback_finds_48khz_after_44100hz() {
    let mut bytes = config(2);
    let start = find(&bytes, &[11, 0x24, 2]);
    bytes[start] = 14;
    bytes[start + 7] = 2;
    bytes.splice(start + 8..start + 8, [0x44, 0xac, 0]);
    let total = (bytes.len() as u16).to_le_bytes();
    bytes[2..4].copy_from_slice(&total);
    assert_eq!(parse(&bytes).unwrap().sample_rate, 48000);
    bytes[start + 7] = 3;
    assert_eq!(parse(&bytes), Err(Error::Descriptor));
}

#[test]
fn composite_speaker_uses_playback_controls_and_actual_pcm_packet_size() {
    let config = Configuration::parse(include_bytes!("fixtures/xplay-audio-config.bin")).unwrap();
    let profile = Profile::parse(&config, 0, 1).unwrap();
    assert_eq!((profile.stream, profile.feature, profile.channels), (1, 2, 2));
    assert_eq!((profile.packet_bytes(), profile.endpoint.packet), (192, 288));
    assert_eq!(profile.frequency_request(), Some([0x22, 1, 0, 1, 5, 0, 3, 0]));
}

#[test]
fn xplay_capture_identifies_streaming_output_terminal_and_advertised_pcm_rates() {
    use aluminos_usb::audio::CaptureProfile;
    let config = Configuration::parse(include_bytes!("fixtures/xplay-audio-config.bin")).unwrap();
    let rates: Vec<_> = CaptureProfile::discover(&config,0).unwrap().into_iter().map(|p|p.sample_rate).collect();
    assert_eq!(rates,[44100,48000]);
    for rate in rates {
        let mic = CaptureProfile::parse(&config, 0, 2, 1, rate).unwrap();
        assert_eq!((mic.channels, mic.endpoint.address, mic.endpoint.packet), (2, 0x84, 256));
    }
    assert!(CaptureProfile::parse(&config, 0, 1, 1, 48000).is_err());
    assert!(CaptureProfile::parse(&config, 0, 2, 1, 96000).is_err());
}

#[test]
fn capture_selects_requested_rate_and_rolls_back_a_short_control_transfer() {
    use aluminos_usb::audio::CaptureProfile;
    let config=Configuration::parse(include_bytes!("fixtures/xplay-audio-config.bin")).unwrap();
    let mic=CaptureProfile::parse(&config,0,2,1,44100).unwrap();
    for received in [2,3] {
        let mut calls=Vec::new();
        let result=mic.activate(|setup,data| {
            calls.push(setup);
            if setup[0]==0x22 {
                assert_eq!(data,[0x44,0xac,0]);
                Ok(received)
            } else { Ok(0) }
        });
        assert_eq!(calls[..2],[[1,11,1,0,2,0,0,0],[0x22,1,0,1,0x84,0,3,0]]);
        if received==2 {
            assert_eq!(result,Err(Error::Completion));
            assert_eq!(calls[2..],[[1,11,0,0,2,0,0,0]]);
        } else { assert_eq!(result,Ok(())); assert_eq!(calls.len(),2); }
    }
}
