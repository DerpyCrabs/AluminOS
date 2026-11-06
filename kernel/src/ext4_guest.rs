//! Qualification only: disposable fixture, real native DMA and Linux metadata code.
use aluminos_block::BlockDevice;
use aluminos_ext4::{FileEvent, InspectFile};
use core::fmt::Write;
pub fn run(d: aluminos_virtio::block::Driver<crate::virtio_device::Backend>, out: &mut impl Write) -> Result<(), &'static str> {
    if d.geometry().sectors != 128*1024*1024/512 || !d.geometry().read_only {
        return Err("ext4 fixture geometry");
    }
    // Inode 12 is checked by the fixture producer, not a production lookup API.
    let mut reader=InspectFile::start(d,12).map_err(|_|"ext4 start")?;
    let mut offset=0u64;
    let mut chunks=0;
    for _ in 0..2_000_000 {
        match reader.poll() {
            Err(error)=>{writeln!(out,"AluminOS: EXT4 error={error:?}").ok();return Err("ext4 read");},
            Ok(None)=>core::hint::spin_loop(),
            Ok(Some(FileEvent::Chunk{offset:actual,bytes}))=>{
                if actual!=offset || bytes.len()!=4096 {return Err("ext4 chunk range");}
                let block=offset/4096;
                let expected=if block%2==0 {65+block as u8} else {0};
                if bytes.iter().any(|&b|b!=expected) {return Err("ext4 file content");}
                offset+=bytes.len() as u64;chunks+=1;
            },
            Ok(Some(FileEvent::End))=>{
                if offset!=17*4096 || chunks!=17 {return Err("ext4 file length");}
                writeln!(out,"AluminOS: EXT4 read inode=12 bytes=69632 chunks=17 holes=8 content=verified").map_err(|_|"console")?;
                writeln!(out,"AluminOS: EXT4 PASS").map_err(|_|"console")?;
                return Ok(());
            },
        }
    }
    Err("ext4 read timeout")
}
