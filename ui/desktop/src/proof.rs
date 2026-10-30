//! Read-only sampled body attestations for guest scanout regressions.
use alloc::vec::Vec;
use aluminos_scene::{Frame,Image,PixelFormat,Rect};
#[derive(Debug)]
pub struct BodyProof {pub source:u64,pub output:u64,pub samples:u32,pub nonuniform:bool,pub regions:Vec<Rect>}
fn pixel(image:&Image,x:u32,y:u32)->[u8;4] {
 let i=y as usize*image.stride()+x as usize*4;let p=&image.bytes()[i..i+4];
 if image.format()==PixelFormat::Bgra8Premultiplied {[p[2],p[1],p[0],p[3]]}else{[p[0],p[1],p[2],p[3]]}
}
fn hash(hash:&mut u64,bytes:&[u8]) {for b in bytes {*hash=(*hash^u64::from(*b)).wrapping_mul(0x100000001b3);}}
pub(crate) fn attest(image:&Image,frame:&Frame,body:Rect,regions:Vec<Rect>)->Option<BodyProof> {
 let mut source=0xcbf29ce484222325;let mut output=source;let mut samples=0;
 let mut first=None;let mut nonuniform=false;
 for r in &regions {for sy in 0..8u32 {for sx in 0..8u32 {
  let x=r.x as u32+(u64::from(sx)*u64::from(r.width)/8) as u32;let y=r.y as u32+(u64::from(sy)*u64::from(r.height)/8) as u32;
  let ix=x.checked_sub(body.x as u32)?;let iy=y.checked_sub(body.y as u32)?;
  if ix>=image.width()||iy>=image.height()||x>=frame.width()||y>=frame.height(){return None;}
  let p=pixel(image,ix,iy);if p[3]!=255{return None;}
  let i=y as usize*frame.stride()+x as usize*4;let q=&frame.bytes()[i..i+4];
  let q=if frame.format()==PixelFormat::Bgra8Premultiplied {[q[2],q[1],q[0]]}else{[q[0],q[1],q[2]]};
  for h in [&mut source,&mut output] {hash(h,&x.to_le_bytes());hash(h,&y.to_le_bytes());}
  hash(&mut source,&p[..3]);hash(&mut output,&q);samples+=1;
  let rgb=[p[0],p[1],p[2]];if let Some(first)=first {nonuniform|=first!=rgb;}else{first=Some(rgb);}
 }}}
 (samples!=0).then_some(BodyProof{source,output,samples,nonuniform,regions})
}
