//! Root identity copied before firmware memory takeover; no ESP writes.
use aluminos_block::{BlockDevice,gpt::{Discover,Guid},partition::Partition};
static ROOT:spin::Once<Guid>=spin::Once::new();
pub fn capture(bytes:&[u8])->Option<()> {
    if bytes.len()!=24 || &bytes[..8]!=b"ALUMROOT" {return None}
    let id:Guid=bytes[8..].try_into().ok()?;if id==[0;16]||ROOT.get().is_some(){return None}
    ROOT.call_once(||id);Some(())
}
pub fn open<D:BlockDevice>(device:D,now:impl FnMut()->u64)->Result<Partition<D>,&'static str>{
    open_with_progress(device,now,||Ok(()))
}
pub fn open_with_progress<D:BlockDevice>(device:D,now:impl FnMut()->u64,progress:impl FnMut()->Result<(),&'static str>)->Result<Partition<D>,&'static str>{
    open_partition(device,*ROOT.get().ok_or("missing boot root identity")?,now,progress)
}
pub fn open_partition<D:BlockDevice>(device:D,id:Guid,mut now:impl FnMut()->u64,mut progress:impl FnMut()->Result<(),&'static str>)->Result<Partition<D>,&'static str>{
    let deadline=now().checked_add(5_000_000_000).ok_or("root deadline")?;
    let mut discovery=Discover::new(device).map_err(|_|"GPT admission")?;
    loop {
        progress()?;
        if let Some((device,table))=discovery.poll().map_err(|_|"GPT discovery")? {
            let entry=table.find(id).ok_or("boot root GUID absent")?;
            // Linux data GUID, little-endian wire representation. Read-only,
            // hidden and no-automount attributes are not admitted as our root.
            if entry.kind!=[0xaf,0x3d,0xc6,0x0f,0x83,0x84,0x72,0x47,0x8e,0x79,0x3d,0x69,0xd8,0x47,0x7d,0xe4] || entry.attributes!=0 {
                return Err("unsupported root partition type/attributes")
            }
            return Partition::new(device,entry.start,entry.sectors).map_err(|_|"root partition range")
        }
        if now()>=deadline{return Err("GPT discovery timeout")}
    }
}
