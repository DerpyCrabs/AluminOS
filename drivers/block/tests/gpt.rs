use aluminos_block::{gpt::{Table,Discover,crc32},BlockDevice,Completion,Error,Geometry};
const TOTAL:u64=4096;
fn put32(b:&mut[u8],at:usize,v:u32){b[at..at+4].copy_from_slice(&v.to_le_bytes());}
fn put64(b:&mut[u8],at:usize,v:u64){b[at..at+8].copy_from_slice(&v.to_le_bytes());}
fn seal(b:&mut[u8]){put32(b,16,0);let crc=crc32(&b[..92]);put32(b,16,crc);}
struct Image{mbr:Vec<u8>,primary:Vec<u8>,backup:Vec<u8>,entries:Vec<u8>}
impl Image{
    fn new()->Self{
        let mut mbr=vec![0;512];mbr[450]=0xee;put32(&mut mbr,454,1);put32(&mut mbr,458,(TOTAL-1) as u32);mbr[510..].copy_from_slice(&[0x55,0xaa]);
        let mut entries=vec![0;16384];entries[..16].fill(1);entries[16..32].fill(2);put64(&mut entries,32,100);put64(&mut entries,40,119);
        entries[128..144].fill(3);entries[144..160].fill(4);put64(&mut entries,160,300);put64(&mut entries,168,399);
        let mut primary=vec![0;512];primary[..8].copy_from_slice(b"EFI PART");put32(&mut primary,8,0x10000);put32(&mut primary,12,92);put64(&mut primary,24,1);put64(&mut primary,32,TOTAL-1);put64(&mut primary,40,34);put64(&mut primary,48,TOTAL-34);primary[56..72].fill(9);put64(&mut primary,72,2);put32(&mut primary,80,128);put32(&mut primary,84,128);put32(&mut primary,88,crc32(&entries));seal(&mut primary);
        let mut backup=primary.clone();put64(&mut backup,24,TOTAL-1);put64(&mut backup,32,1);put64(&mut backup,72,TOTAL-33);seal(&mut backup);
        Self{mbr,primary,backup,entries}
    }
    fn parse(&self)->Result<Table,Error>{Table::parse(TOTAL,&self.mbr,&self.primary,&self.entries,&self.backup,&self.entries)}
    fn reseal(&mut self){for h in [&mut self.primary,&mut self.backup]{put32(h,88,crc32(&self.entries));seal(h);}}
    fn disk(&self)->Device{
        let mut bytes=vec![0;TOTAL as usize*512];
        for (lba,data) in [(0,&self.mbr),(1,&self.primary),(2,&self.entries),(TOTAL-33,&self.entries),(TOTAL-1,&self.backup)]{
            bytes[lba as usize*512..lba as usize*512+data.len()].copy_from_slice(data);
        }
        Device{bytes,pending:None,reads:Vec::new()}
    }
}
#[test]
fn crc_standard_vector_and_valid_table(){
    assert_eq!(crc32(b"123456789"),0xcbf43926);
    let table=Image::new().parse().unwrap();assert_eq!(table.entries.len(),2);
    let entry=table.find([4;16]).unwrap();assert_eq!((entry.start,entry.sectors),(300,100));assert!(table.find([5;16]).is_none());
}
#[test]
fn rejects_corrupt_headers_arrays_and_hybrid_mbr(){
    let mut i=Image::new();i.primary[60]^=1;assert_eq!(i.parse(),Err(Error::Device));
    let mut i=Image::new();i.backup[60]^=1;assert_eq!(i.parse(),Err(Error::Device));
    let mut i=Image::new();i.entries[16]^=1;assert_eq!(i.parse(),Err(Error::Device));
    let mut i=Image::new();i.mbr[466]=0x83;assert_eq!(i.parse(),Err(Error::Unsupported));
    let i=Image::new();assert_eq!(Table::parse(TOTAL,&i.mbr,&i.primary,&i.entries[..128],&i.backup,&i.entries),Err(Error::Device));
}
#[test]
fn rejects_valid_crc_but_unsafe_ranges_or_identity(){
    for (at,value) in [(32,0),(40,34),(40,TOTAL-1),(32,u64::MAX)]{
        let mut i=Image::new();put64(&mut i.entries,at,value);i.reseal();assert!(i.parse().is_err());
    }
    let mut i=Image::new();put64(&mut i.entries,160,110);i.reseal();assert!(i.parse().is_err());
    let mut i=Image::new();i.entries[144..160].fill(2);i.reseal();assert!(i.parse().is_err());
    let mut i=Image::new();put64(&mut i.primary,72,100);seal(&mut i.primary);assert!(i.parse().is_err());
    let mut i=Image::new();put64(&mut i.backup,72,2);seal(&mut i.backup);assert!(i.parse().is_err());
    let mut i=Image::new();i.backup[56]=8;seal(&mut i.backup);assert!(i.parse().is_err());
    let mut i=Image::new();put32(&mut i.primary,80,u32::MAX);seal(&mut i.primary);assert_eq!(i.parse(),Err(Error::Unsupported));
}
struct Device{bytes:Vec<u8>,pending:Option<Completion>,reads:Vec<(u64,u32)>}
impl BlockDevice for Device{
    fn geometry(&self)->Geometry{Geometry{sectors:TOTAL,read_only:false}}
    fn queue_depth(&self)->usize{8}
    fn max_transfer_sectors(&self)->u32{3}
    fn supports_flush(&self)->bool{true}
    fn try_read(&mut self,sector:u64,sectors:u32)->Result<(),Error>{
        assert!(self.pending.is_none());assert!((1..=3).contains(&sectors));assert!(sector+u64::from(sectors)<=TOTAL);
        self.reads.push((sector,sectors));let first=sector as usize*512;
        self.pending=Some(Completion::Read{sector,data:self.bytes[first..first+sectors as usize*512].to_vec()});Ok(())
    }
    fn try_write(&mut self,_:u64,_:&[u8])->Result<(),Error>{panic!("GPT discovery must not write")}
    fn try_flush(&mut self)->Result<(),Error>{panic!("GPT discovery must not flush")}
    fn poll(&mut self)->Result<Option<Completion>,Error>{Ok(self.pending.take())}
}
#[test]
fn discovers_using_bounded_transport_reads_and_returns_owner(){
    let mut reader=Discover::new(Image::new().disk()).unwrap();
    for _ in 0..100 {
        if let Some((device,table))=reader.poll().unwrap(){
            assert_eq!(table.entries.len(),2);assert!(device.pending.is_none());
            assert_eq!(device.reads.len(),25);assert!(reader.poll().is_err());return;
        }
    }
    panic!("GPT discovery failed to terminate")
}
#[test]
fn damaged_table_is_terminal_without_any_write(){
    let mut i=Image::new();i.backup[60]^=1;
    let mut reader=Discover::new(i.disk()).unwrap();
    for _ in 0..100 {if reader.poll().is_err(){assert!(reader.poll().is_err());return;}}
    panic!("corruption accepted")
}
#[test]
fn accepts_the_actual_boot_image_builders_wire_format(){
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output=std::process::Command::new("python3").args(["-B","-c",r#"
import sys,struct
sys.path.insert(0,'toolchains/boot')
from image import tables
regions,layout=tables(131072,262144,'native-parser-interop')
r=dict(regions);total=layout['sectors']
sys.stdout.buffer.write(struct.pack('<Q',total)+r[0]+r[1]+r[total-1]+r[2]+r[total-33])
"#]).current_dir(root).output().unwrap();
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    let b=output.stdout;assert_eq!(b.len(),8+3*512+2*16384);
    let total=u64::from_le_bytes(b[..8].try_into().unwrap());
    let table=Table::parse(total,&b[8..520],&b[520..1032],&b[1544..17928],&b[1032..1544],&b[17928..]).unwrap();
    assert_eq!(table.entries.len(),2);assert_eq!(table.entries[0].start,2048);
    assert_eq!(table.entries[1].sectors,262144);
    assert_eq!(table.entries[1].start,133120);
}
