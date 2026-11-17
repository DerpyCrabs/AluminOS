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
 for (prefix,offset,value) in [(vec![9,0x24,1],5,44),(vec![12,0x24,2],3,0),(vec![13,0x24,6],4,9),(vec![9,0x24,3],3,5),(vec![9,0x24,3],7,5),(vec![7,0x24,1],3,9),(vec![9,5],4,190),(vec![7,0x25,1],3,1)]{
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
