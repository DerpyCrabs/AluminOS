use aluminos_usb::{bot::{Data,Completion,Status},scsi::{self,Commands,Capacity,Disk,Error,Sense}};
#[test]fn report_lun_lists_reject_truncation_duplicates_and_unsupported_addresses(){
    let mut full=vec![0;8+256*8];full[..4].copy_from_slice(&2048u32.to_be_bytes());
    for lun in 0..256 {full[8+lun*8+1]=lun as u8;}
    assert_eq!(scsi::parse_luns(&full).unwrap(),(0..=255).collect::<Vec<u8>>());
    for n in 0..full.len(){assert!(scsi::parse_luns(&full[..n]).is_err(),"truncated {n}");}
    for size in [0,1,7,9,2049,u32::MAX] {let mut b=full.clone();b[..4].copy_from_slice(&size.to_be_bytes());assert!(scsi::parse_luns(&b).is_err());}
    let mut b=full.clone();b[17]=0;assert_eq!(scsi::parse_luns(&b),Err(Error::Malformed));
    for offset in [4,5,6,7]{let mut b=full.clone();b[offset]=1;assert_eq!(scsi::parse_luns(&b),Err(Error::Malformed));}
    for offset in [8,10,11,12,13,14,15]{let mut b=full.clone();b[offset]=1;assert_eq!(scsi::parse_luns(&b),Err(Error::Unsupported));}
    full.push(0);assert_eq!(scsi::parse_luns(&full),Err(Error::Malformed));
}
struct Model {large:bool,readonly:bool,cdrom:bool,attention:u8,fail_write:bool,flush:bool,short:bool,commands:Vec<Vec<u8>>,sense:Sense}
impl Default for Model {fn default()->Self {Self{large:false,readonly:false,cdrom:false,attention:0,fail_write:false,flush:true,short:false,commands:Vec::new(),sense:Sense{key:0,asc:0,ascq:0}}}}
impl Commands for Model {
    fn execute(&mut self,lun:u8,cdb:&[u8],data:Data<'_>)->aluminos_usb::Result<Completion> {
        assert_eq!(lun,2);self.commands.push(cdb.to_vec());let mut status=Status::Passed;
        let processed=match data {
            Data::In(bytes)=>{
                bytes.fill(0);
                match cdb[0] {
                    0x12=>{assert_eq!(cdb,[0x12,0,0,0,36,0]);bytes[0]=if self.cdrom{5}else{0};bytes[3]=2;bytes[4]=31;},
                    0x25=>{assert_eq!(cdb,[0x25,0,0,0,0,0,0,0,0,0]);bytes[..4].copy_from_slice(&(if self.large{u32::MAX}else{1023u32}).to_be_bytes());bytes[4..8].copy_from_slice(&512u32.to_be_bytes());},
                    0x9e=>{assert_eq!(cdb,[0x9e,0x10,0,0,0,0,0,0,0,0,0,0,0,32,0,0]);bytes[..8].copy_from_slice(&0x1_0000_0000u64.to_be_bytes());bytes[8..12].copy_from_slice(&4096u32.to_be_bytes());},
                    0x1a=>{assert_eq!(cdb,[0x1a,8,0x3f,0,4,0]);bytes[0]=3;bytes[2]=if self.readonly{0x80}else{0};},
                    3=>{assert_eq!(cdb,[3,0,0,0,252,0]);bytes[0]=0x70;bytes[2]=self.sense.key;bytes[7]=10;bytes[12]=self.sense.asc;bytes[13]=self.sense.ascq;return Ok(Completion{status,processed:18});},
                    0x88=>{bytes.fill(0x5a);},
                    _=>panic!("unexpected input command"),
                }
                bytes.len() as u32-u32::from(self.short)
            },
            Data::Out(bytes)=>{assert_eq!(cdb[0],0x8a);assert!(bytes.iter().all(|b|*b==0xa5));if self.fail_write {status=Status::Failed;self.sense=Sense{key:7,asc:0x27,ascq:0};}bytes.len() as u32},
            Data::None=>{
                match cdb[0] {
                    0=>{assert_eq!(cdb,[0;6]);if self.attention!=0 {self.attention-=1;status=Status::Failed;self.sense=Sense{key:6,asc:0x28,ascq:1};}},
                    0x35=>{assert_eq!(cdb,[0x35,0,0,0,0,0,0,0,0,0]);if !self.flush {status=Status::Failed;self.sense=Sense{key:5,asc:0x20,ascq:0};}},
                    _=>panic!("unexpected no-data command"),
                }0
            },
        };Ok(Completion{status,processed})
    }
}
#[test]fn discover_read_write_and_flush_keep_lun_and_block_geometry() {
    let mut model=Model::default();let disk=Disk::discover(&mut model,2).unwrap();
    assert_eq!(disk.capacity,Capacity{blocks:1024,block_bytes:512});assert!(!disk.read_only);assert!(disk.supports_flush);
    let mut data=[0;1024];disk.read(&mut model,1022,&mut data).unwrap();assert_eq!(data,[0x5a;1024]);
    assert_eq!(model.commands.last().unwrap(),&[0x88,0,0,0,0,0,0,0,3,254,0,0,0,2,0,0]);
    disk.write(&mut model,4,&[0xa5;512]).unwrap();disk.flush(&mut model).unwrap();
}
#[test]fn sentinel_capacity_uses_16_byte_command_and_keeps_4k_blocks() {
    let mut model=Model{large:true,..Default::default()};let disk=Disk::discover(&mut model,2).unwrap();
    assert_eq!(disk.capacity,Capacity{blocks:0x1_0000_0001,block_bytes:4096});
    let mut bytes=[0;4096];disk.read(&mut model,0x1_0000_0000,&mut bytes).unwrap();
    assert_eq!(model.commands.last().unwrap(),&[0x88,0,0,0,0,1,0,0,0,0,0,0,0,1,0,0]);
    assert_eq!(disk.read(&mut model,0,&mut[0;512]),Err(Error::Bounds));
}
#[test]fn unit_attention_retries_only_readiness_and_is_bounded() {
    let mut model=Model{attention:2,..Default::default()};Disk::discover(&mut model,2).unwrap();
    assert_eq!(model.commands.iter().filter(|c|c[0]==0).count(),3);
    let mut model=Model{attention:4,..Default::default()};
    assert!(matches!(Disk::discover(&mut model,2),Err(Error::Command(Sense{key:6,asc:0x28,ascq:1}))));
    assert_eq!(model.commands.iter().filter(|c|c[0]==0).count(),3);
}
#[test]fn readonly_and_unsupported_flush_reject_without_new_io() {
    let mut model=Model{readonly:true,flush:false,..Default::default()};let disk=Disk::discover(&mut model,2).unwrap();
    assert!(disk.read_only);assert!(!disk.supports_flush);let count=model.commands.len();
    assert_eq!(disk.write(&mut model,0,&[0xa5;512]),Err(Error::Unsupported));assert_eq!(disk.flush(&mut model),Err(Error::Unsupported));assert_eq!(model.commands.len(),count);
}
#[test]fn failed_write_returns_real_sense_without_replay() {
    let mut model=Model{fail_write:true,..Default::default()};let disk=Disk::discover(&mut model,2).unwrap();
    assert_eq!(disk.write(&mut model,0,&[0xa5;512]),Err(Error::Command(Sense{key:7,asc:0x27,ascq:0})));
    assert_eq!(model.commands.iter().filter(|c|c[0]==0x8a).count(),1);
}
#[test]fn cdrom_and_short_discovery_are_not_admitted_as_disks() {
    assert!(matches!(Disk::discover(&mut Model{cdrom:true,..Default::default()},2),Err(Error::Unsupported)));
    assert!(matches!(Disk::discover(&mut Model{short:true,..Default::default()},2),Err(Error::Malformed)));
}
#[test]fn range_alignment_and_overflow_checks_precede_io() {
    let capacity=Capacity{blocks:1024,block_bytes:512};
    for lba in [0,1,1023,1024,u64::MAX] {for bytes in [0,1,511,512,513,1024,usize::MAX] {
        let valid=bytes!=0 && bytes%512==0 && bytes/512<=u32::MAX as usize && lba.checked_add((bytes/512) as u64).is_some_and(|end|end<=1024);
        assert_eq!(capacity.command(false,lba,bytes).is_ok(),valid);
    }}
    assert_eq!(Capacity{blocks:1,block_bytes:0}.command(false,0,512),Err(Error::Unsupported));
}
#[test]fn capacity_parsers_reject_truncation_unusable_sizes_and_overflow() {
    for size in 0..32 {assert!(Capacity::read16(&vec![0;size]).is_err());}
    for block_bytes in [0u32,1,511,513,8192,u32::MAX] {
        let mut bytes=[0;8];bytes[4..].copy_from_slice(&block_bytes.to_be_bytes());assert!(Capacity::read10(&bytes).is_err());
    }
    let mut bytes=[0;32];bytes[..8].copy_from_slice(&u64::MAX.to_be_bytes());bytes[8..12].copy_from_slice(&512u32.to_be_bytes());assert_eq!(Capacity::read16(&bytes),Err(Error::Bounds));
    bytes[..8].copy_from_slice(&(u64::MAX/512).to_be_bytes());assert_eq!(Capacity::read16(&bytes),Err(Error::Bounds));
}
#[test]fn fixed_and_descriptor_sense_validate_available_bytes() {
    let mut fixed=[0;18];fixed[0]=0x70;fixed[2]=7;fixed[7]=10;fixed[12]=0x27;
    assert_eq!(Sense::parse(&fixed),Ok(Sense{key:7,asc:0x27,ascq:0}));
    for n in 0..18 {assert_eq!(Sense::parse(&fixed[..n]),Err(Error::Malformed));}
    assert_eq!(Sense::parse(&[0x72,5,0x20,0,0,0,0,0]),Ok(Sense{key:5,asc:0x20,ascq:0}));
    fixed[0]=0x75;assert_eq!(Sense::parse(&fixed),Err(Error::Malformed));
}

#[test]fn readiness_reprobes_transient_check_condition_but_preserves_persistent_error() {
    struct Startup {model:Model,remaining:u8,checks:usize}
    impl Commands for Startup {
        fn execute(&mut self,lun:u8,cdb:&[u8],data:Data<'_>)->aluminos_usb::Result<Completion> {
            if cdb[0]==0 {
                self.checks+=1;
                if self.remaining>0 {
                    self.remaining-=1;self.model.sense=Sense{key:5,asc:0x25,ascq:0};
                    return Ok(Completion{status:Status::Failed,processed:0});
                }
            }
            self.model.execute(lun,cdb,data)
        }
    }
    for remaining in [1,3] {
        let mut model=Startup{model:Model::default(),remaining,checks:0};
        let result=Disk::discover(&mut model,2);
        if remaining==1 {assert!(result.is_ok());assert_eq!(model.checks,2);}
        else {assert!(matches!(result,Err(Error::Command(Sense{key:5,asc:0x25,ascq:0}))));assert_eq!(model.checks,3);}
        assert!(!model.model.commands.iter().any(|c|c[0]==0x8a));
    }
}
