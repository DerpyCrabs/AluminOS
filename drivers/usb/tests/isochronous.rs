use aluminos_usb::{isochronous::{self,Schedule,Pending},ring::{Trb,Producer},Error};
#[test]fn full_speed_pcm_packets_encode_exact_isoch_fields(){
 for channels in [2,6,8]{let n=channels*96;for schedule in [Schedule::Asap,Schedule::Frame(0),Schedule::Frame(2047)]{
  let t=isochronous::full_speed_out(0x12340000,n,n as u16,schedule).unwrap();
  assert_eq!(t.parameter,0x12340000);assert_eq!(t.status,n as u32);assert_eq!(t.kind(),5);
  assert_eq!(t.control,5<<10|1<<5|match schedule{Schedule::Asap=>1<<31,Schedule::Frame(f)=>u32::from(f)<<20});
 }}
}
#[test]fn invalid_lengths_frames_overflow_and_dma_boundaries_are_rejected(){
 for (address,n,max,when) in [(0,0,192,Schedule::Asap),(0,193,192,Schedule::Asap),(0,1024,1024,Schedule::Asap),(0,1,0,Schedule::Asap),(0xffff,2,192,Schedule::Asap),(u64::MAX,192,192,Schedule::Asap),(0,192,192,Schedule::Frame(2048))]{assert_eq!(isochronous::full_speed_out(address,n,max,when),Err(Error::Bounds));}
 assert!(isochronous::full_speed_out(0xff40,192,192,Schedule::Frame(2047)).is_ok());
}
#[test]fn receipts_reject_short_wrong_identity_and_missed_intervals(){
 let pending=Pending::new(0x1000,192,4,2).unwrap();let good=Trb::new(32,0x1000,1<<24,4<<24|2<<16);
 assert_eq!(pending.receipt(good),Ok(192));
 for e in [Trb{parameter:0x1010,..good},Trb{control:good.control|4,..good},Trb{control:3<<24|2<<16|32<<10,..good},Trb{control:4<<24|3<<16|32<<10,..good},Trb{status:1<<24|1,..good},Trb{status:13<<24|4,..good},Trb{status:1<<24|193,..good}]{assert_eq!(pending.receipt(e),Err(Error::Completion));}
 assert_eq!(pending.receipt(Trb{status:23<<24,..good}),Err(Error::Timeout));assert_eq!(pending.receipt(Trb{status:6<<24,..good}),Err(Error::Stall));
 for code in [2,3,4,14,15,26]{assert_eq!(pending.receipt(Trb{status:code<<24,..good}),Err(Error::Completion));}
}
#[test]fn iso_packets_preserve_producer_cycles_through_many_wraps(){
 let mut ring=Producer::new(0x1000,16).unwrap();let mut cycles=0;
 for n in 0..4096{
  let t=isochronous::full_speed_out(0x20000,192,192,Schedule::Frame((n%2048) as u16)).unwrap();
  let entry=ring.submit(t).unwrap();assert_eq!(entry.trb.kind(),5);assert_eq!(entry.trb.control&!1,t.control);
  assert_eq!(entry.trb.control&1,u32::from(cycles%2==0));
  if let Some((offset,link))=entry.link{assert_eq!(offset,15*16);assert_eq!(link.kind(),6);assert_eq!(link.control&1,entry.trb.control&1);cycles+=1;}
  let pending=Pending::new(0x1000+entry.offset as u64,192,1,2).unwrap();assert_eq!(pending.receipt(Trb::new(32,0x1000+entry.offset as u64,1<<24,1<<24|2<<16)),Ok(192));ring.complete(1).unwrap();
 }
 assert!(cycles>250);assert_eq!(ring.available(),14);
}
