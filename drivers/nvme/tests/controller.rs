use aluminos_nvme::{controller::{Bus, Controller, DMA_BYTES, IO_CQ, IO_LARGE_SLOTS, IO_PAYLOAD_BYTES, IO_SLOTS, IO_SMALL_PAYLOAD_BYTES, IO_SMALL_SLOTS, IO_SQ, PAGE, PAYLOAD_LARGE, PAYLOAD_SMALL}, Error, Result};
use std::{cell::{Cell,RefCell}, rc::Rc, collections::BTreeMap};
const BASE:u64=0x1234_0000_0000;
struct State {
    transfers:Vec<(aluminos_nvme::controller::Operation,usize)>,
    io_pending:Vec<[u8;64]>, io_commands:Vec<[u8;64]>, io_head:usize, io_cq_tail:usize, io_phase:bool, io_entries:usize,
    io_delay:bool, io_status:u16, io_bad_cid:bool, io_ack_error:bool, io_doorbell_error:bool,
    disks:BTreeMap<u32,Vec<u8>>, flushes:usize, namespace_read_only:bool,
    regs:Vec<u32>, memory:Vec<u8>, commands:Vec<[u8;64]>, events:Vec<&'static str>,
    sq_head:usize, cq_tail:usize, phase:bool, acquired:bool, published:bool,
    silent:bool, no_ready:bool, no_stop:bool, no_shutdown:bool, bad_cid:bool,
    doorbell_error:bool, command_error:bool, identify_valid:bool, identify_apst:bool, apst_reject:bool, apst_table:Option<[u8;256]>, fail_opcode:Option<u8>, cq_created:bool, sq_created:bool, drops:usize,
}
impl State {
    fn new()->Self {
        let mut regs=vec![0;0x2000/4];regs[0]=15;regs[1]=1<<5;
        Self {transfers:vec![],io_pending:vec![],io_commands:vec![],io_head:0,io_cq_tail:0,io_phase:true,io_entries:16,
            io_delay:false,io_status:0,io_bad_cid:false,io_ack_error:false,io_doorbell_error:false,
            disks:BTreeMap::new(),flushes:0,namespace_read_only:false,regs,memory:vec![0xa5;DMA_BYTES],commands:vec![],events:vec![],
            sq_head:0,cq_tail:0,phase:true,acquired:false,published:false,
            silent:false,no_ready:false,no_stop:false,no_shutdown:false,bad_cid:false,
            doorbell_error:false,command_error:false,identify_valid:false,identify_apst:false,apst_reject:false,apst_table:None,fail_opcode:None,cq_created:false,sq_created:false,drops:0}
    }
    fn complete_io(&mut self, index:usize) {
        let cmd=self.io_pending.remove(index);
        let ns=u32::from_le_bytes(cmd[4..8].try_into().unwrap());
        let cid=u16::from_le_bytes(cmd[2..4].try_into().unwrap());
        assert!([1,9].contains(&ns));
        let first=u64::from_le_bytes(cmd[24..32].try_into().unwrap());
        let second=u64::from_le_bytes(cmd[32..40].try_into().unwrap());
        if cmd[0]==0 {assert_eq!((first,second),(0,0));if self.io_status==0{self.flushes+=1;}}
        else {
            assert!([1,2].contains(&cmd[0]));
            let block=if ns==9{4096}else{512};
            let bytes=(usize::from(u16::from_le_bytes(cmd[48..50].try_into().unwrap()))+1)*block;
            let lba=u64::from_le_bytes(cmd[40..48].try_into().unwrap()) as usize;
            let offset=(first-BASE) as usize;
            let in_large = offset >= PAYLOAD_LARGE
                && offset < PAYLOAD_SMALL
                && (offset - PAYLOAD_LARGE) % IO_PAYLOAD_BYTES == 0
                && bytes <= IO_PAYLOAD_BYTES;
            let in_small = offset >= PAYLOAD_SMALL
                && offset < PAYLOAD_SMALL + IO_SMALL_SLOTS * IO_SMALL_PAYLOAD_BYTES
                && (offset - PAYLOAD_SMALL) % IO_SMALL_PAYLOAD_BYTES == 0
                && bytes <= IO_SMALL_PAYLOAD_BYTES;
            assert!(in_large || in_small, "unexpected bounce offset={offset:#x} bytes={bytes}");
            if bytes > 2 * PAGE {
                let list = (second - BASE) as usize;
                assert_eq!(list % PAGE, 0);
                for page in 1..bytes.div_ceil(PAGE) {
                    let entry = list + (page - 1) * 8;
                    let addr = u64::from_le_bytes(self.memory[entry..entry+8].try_into().unwrap());
                    assert_eq!(addr, first + (page * PAGE) as u64);
                }
            } else {
                assert_eq!(second, if bytes > PAGE { first + PAGE as u64 } else { 0 });
            }
            assert!(offset+bytes<=self.memory.len());
            let disk=self.disks.entry(ns).or_insert_with(||vec![0;1024*block]);
            if self.io_status==0 {
                if cmd[0]==1 {disk[lba*block..lba*block+bytes].copy_from_slice(&self.memory[offset..offset+bytes]);}
                else {self.memory[offset..offset+bytes].copy_from_slice(&disk[lba*block..lba*block+bytes]);}
            }
        }
        let mut c=[0;16];c[8..10].copy_from_slice(&(self.io_head as u16).to_le_bytes());c[10..12].copy_from_slice(&1u16.to_le_bytes());
        c[12..14].copy_from_slice(&(if self.io_bad_cid {cid^0x80}else{cid}).to_le_bytes());
        c[14..16].copy_from_slice(&((self.io_status<<1)|u16::from(self.io_phase)).to_le_bytes());
        let offset=IO_CQ+self.io_cq_tail*16;self.memory[offset..offset+16].copy_from_slice(&c);
        self.io_cq_tail+=1;if self.io_cq_tail==self.io_entries {self.io_cq_tail=0;self.io_phase=!self.io_phase;}
        self.acquired=false;
    }
}
struct Model { state:Rc<RefCell<State>>, clock:Cell<u64> }
impl aluminos_nvme::controller::InterruptBus for Model {
    type Route=bool;
    fn enable_interrupts(&mut self, fail:bool)->Result<()> {
        self.state.borrow_mut().events.push("irq-enable");
        if fail {Err(Error::Controller)}else{Ok(())}
    }
}
impl Drop for Model {fn drop(&mut self){let mut s=self.state.borrow_mut();assert_eq!(s.regs[0x14/4]&1,0,"freed DMA while controller enabled");s.drops+=1;}}
impl Bus for Model {
    fn completed_transfer(&mut self, operation: aluminos_nvme::controller::Operation, bytes: usize) {
        self.state.borrow_mut().transfers.push((operation,bytes));
    }
    fn dma_base(&self)->u64{BASE}
    fn dma_bytes(&self)->usize{DMA_BYTES}
    fn bar_bytes(&self)->u64{0x2000}
    fn read_reg(&mut self,offset:usize)->Result<u32>{Ok(self.state.borrow().regs[offset/4])}
    fn write_reg(&mut self,offset:usize,value:u32)->Result<()> {
        let mut s=self.state.borrow_mut();
        if offset==0x14 {
            if value&1==0 {
                s.events.push("disable");
                if !s.no_stop || s.regs[0x14/4]&1==0 {
                    s.regs[0x1c/4]=0;s.regs[offset/4]=value;
                    s.sq_head=0;s.cq_tail=0;s.phase=true;s.cq_created=false;s.sq_created=false;
                    s.io_head=0;s.io_cq_tail=0;s.io_phase=true;s.io_pending.clear();
                }
                return Ok(());
            }
            if value&(1<<14)!=0 {
                s.events.push("shutdown");s.regs[0x1c/4]=if s.no_shutdown{1}else{9};
            } else {
                assert!(s.published);assert!(s.memory.iter().all(|&b|b==0));
                s.events.push("enable");s.regs[0x1c/4]=u32::from(!s.no_ready);
            }
        }
        s.regs[offset/4]=value;
        if offset==0x1000 {
            assert!(s.published);s.events.push("submit");
            let start=s.sq_head*64;let cmd:[u8;64]=s.memory[start..start+64].try_into().unwrap();
            let prp=u64::from_le_bytes(cmd[24..32].try_into().unwrap());
            let cdw10=u32::from_le_bytes(cmd[40..44].try_into().unwrap());
            let cdw11=u32::from_le_bytes(cmd[44..48].try_into().unwrap());
            match cmd[0] {
                6=>assert_eq!(prp,BASE+2*PAGE as u64),
                9=>match cdw10 {
                    7=>assert_eq!((prp,cdw11),(0,0)),
                    0x0c=>{
                        assert_eq!((prp,cdw11),(BASE+2*PAGE as u64,1));
                        let mut table=[0u8;256];
                        table.copy_from_slice(&s.memory[2*PAGE..2*PAGE+256]);
                        s.apst_table=Some(table);
                    }
                    _=>panic!("unexpected set-features fid"),
                },
                5=>{
                    let expected_entries = ((s.regs[0] & 0xffff) + 1).min(128);
                    s.io_entries = expected_entries as usize;
                    assert_eq!((prp,cdw10),(BASE+IO_CQ as u64,1|((expected_entries-1)<<16)));
                    assert_eq!(cdw11,if s.events.contains(&"irq-enable"){3}else{1});assert!(!s.cq_created);
                },
                1=>{
                    let expected_entries = ((s.regs[0] & 0xffff) + 1).min(128);
                    assert_eq!((prp,cdw10,cdw11),(BASE+IO_SQ as u64,1|((expected_entries-1)<<16),1|(1<<16)));
                    assert!(s.cq_created);assert!(!s.sq_created);
                },
                _=>panic!("unexpected admin opcode"),
            }
            if s.fail_opcode!=Some(cmd[0]) {
                if cmd[0]==5{s.cq_created=true;}if cmd[0]==1{s.sq_created=true;}
            }
            assert_eq!(&cmd[32..40],&[0;8]);
            s.commands.push(cmd);s.sq_head=value as usize;
            if !s.silent {
                let byte=cmd[4].wrapping_add(cmd[40]);s.memory[2*PAGE..3*PAGE].fill(byte);
                if s.identify_valid && cmd[0]==6 {
                    let ns=u32::from_le_bytes(cmd[4..8].try_into().unwrap());
                    let read_only=s.namespace_read_only;
                    let apst=s.identify_apst;
                    let page=&mut s.memory[2*PAGE..3*PAGE];page.fill(0);
                    match cmd[40] {
                        1=>{
                            page[512]=0x66;page[513]=0x44;page[516..520].copy_from_slice(&9u32.to_le_bytes());page[77]=5;
                            if apst {
                                page[263]=3; // 4 power states
                                page[265]=1; // APSTA=1
                                page[2048..2050].copy_from_slice(&350u16.to_le_bytes());
                                let ps3 = 2048 + 3 * 32;
                                page[ps3..ps3+2].copy_from_slice(&200u16.to_le_bytes());
                                page[ps3+3]=0x03; // MPS=1, NOPS=1
                                page[ps3+4..ps3+8].copy_from_slice(&2000u32.to_le_bytes());
                                page[ps3+8..ps3+12].copy_from_slice(&3000u32.to_le_bytes());
                            }
                        },
                        0=>{page[..8].copy_from_slice(&1024u64.to_le_bytes());page[8..16].copy_from_slice(&1024u64.to_le_bytes());page[130]=if ns==9{12}else{9};page[99]=u8::from(read_only);},
                        2=>{for (i,id) in [1u32,9].into_iter().filter(|&id|id>ns).enumerate(){page[i*4..i*4+4].copy_from_slice(&id.to_le_bytes());}},
                        _=>panic!("unexpected CNS"),
                    }
                }
                let mut c=[0;16];c[8..10].copy_from_slice(&(value as u16).to_le_bytes());
                c[12..14].copy_from_slice(&cmd[2..4]);if s.bad_cid{c[12]^=0x80;}
                let apst_err = cmd[0]==9 && cdw10==0x0c && s.apst_reject;
                let status=u16::from(s.phase) | if s.command_error || s.fail_opcode==Some(cmd[0]) || apst_err {2}else{0};
                c[14..16].copy_from_slice(&status.to_le_bytes());
                let start=PAGE+s.cq_tail*16;s.memory[start..start+16].copy_from_slice(&c);
                s.cq_tail+=1;if s.cq_tail==16{s.cq_tail=0;s.phase=!s.phase;}
            }
            s.acquired=false;
            if s.doorbell_error{return Err(Error::Controller);}
        }
        if offset==0x1008 {
            assert!(s.sq_created && s.cq_created && s.published);
            let start=IO_SQ+s.io_head*64;let cmd=s.memory[start..start+64].try_into().unwrap();
            s.io_head=value as usize;s.io_commands.push(cmd);s.io_pending.push(cmd);
            if !s.io_delay{s.complete_io(0);}
            if s.io_doorbell_error{return Err(Error::Controller);}
        }
        if offset==0x100c {
            assert!(s.acquired && s.published);
            if s.io_ack_error{return Err(Error::Controller);}
        }
        if offset==0x1004 {assert!(s.acquired);assert!(s.published);s.events.push("ack");}
        Ok(())
    }
    fn read_word(&mut self,offset:usize)->Result<u32>{let s=self.state.borrow();Ok(u32::from_le_bytes(s.memory[offset..offset+4].try_into().unwrap()))}
    fn read_bytes(&mut self,offset:usize,out:&mut[u8])->Result<()>{let s=self.state.borrow();assert!(s.acquired);out.copy_from_slice(&s.memory[offset..offset+out.len()]);Ok(())}
    fn write_bytes(&mut self,offset:usize,input:&[u8])->Result<()>{let mut s=self.state.borrow_mut();s.memory[offset..offset+input.len()].copy_from_slice(input);s.published=false;Ok(())}
    fn acquire(&mut self){let mut s=self.state.borrow_mut();s.acquired=true;s.events.push("acquire");}
    fn publish(&mut self){let mut s=self.state.borrow_mut();s.published=true;s.events.push("publish");}
    fn now_ns(&self)->u64{let n=self.clock.get();self.clock.set(n+1_000_000);n}
}
fn model()->(Model,Rc<RefCell<State>>){let state=Rc::new(RefCell::new(State::new()));(Model{state:state.clone(),clock:Cell::new(0)},state)}
#[test]
fn identify_wraps_admin_queues_and_normal_shutdown_fences_dma() {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();
    assert_eq!(state.borrow().regs[0x0c/4],u32::MAX);
    assert_eq!(state.borrow().regs[0x24/4],15|(15<<16));
    assert_eq!(state.borrow().regs[0x2c/4],(BASE>>32) as u32);
    assert_eq!(c.identify_controller().unwrap(),[1;PAGE]);
    for n in 1..200 {assert_eq!(c.identify_namespace(n).unwrap(),[n as u8;PAGE]);}
    assert_eq!(state.borrow().commands.len(),200);
    c.shutdown().unwrap();c.shutdown().unwrap();
    assert_eq!(c.identify_controller(),Err(Error::Controller));drop(c);
    let s=state.borrow();assert_eq!(s.drops,1);
    assert_eq!(s.events.iter().filter(|&&e|e=="shutdown").count(),1);
    let at=s.events.iter().position(|&e|e=="shutdown").unwrap();assert_eq!(&s.events[at..],&["shutdown","disable","acquire"]);
}
#[test]
fn namespace_bounds_do_not_publish_commands_and_device_errors_are_not_success() {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();
    for ns in [0,u32::MAX]{assert_eq!(c.identify_namespace(ns),Err(Error::Bounds));}
    assert!(state.borrow().commands.is_empty());state.borrow_mut().command_error=true;
    assert_eq!(c.identify_controller(),Err(Error::Unsupported));
    state.borrow_mut().command_error=false;assert_eq!(c.identify_controller().unwrap(),[1;PAGE]);
}
#[test]
fn malformed_or_missing_completion_poison_future_commands() {
    for bad in [true,false]{let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();
        if bad{state.borrow_mut().bad_cid=true;}else{state.borrow_mut().silent=true;}
        assert_eq!(c.identify_controller(),Err(if bad{Error::Completion}else{Error::Timeout}));
        assert_eq!(c.identify_controller(),Err(Error::Controller));assert_eq!(state.borrow().commands.len(),1);
        drop(c);assert_eq!(state.borrow().drops,1);
    }
}
#[test]
fn uncertain_doorbell_failure_never_reuses_published_command() {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();state.borrow_mut().doorbell_error=true;
    assert_eq!(c.identify_controller(),Err(Error::Controller));
    assert_eq!(c.identify_controller(),Err(Error::Controller));assert_eq!(state.borrow().commands.len(),1);
    drop(c);assert_eq!(state.borrow().drops,1);
}
#[test]
fn failed_shutdown_reports_error_but_successful_reset_permits_release() {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();state.borrow_mut().no_shutdown=true;
    assert_eq!(c.shutdown(),Err(Error::Timeout));drop(c);assert_eq!(state.borrow().drops,1);
}
#[test]
fn unresponsive_controller_retains_entire_dma_owner_on_drop() {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();state.borrow_mut().no_stop=true;
    assert_eq!(c.shutdown(),Err(Error::Controller));drop(c);
    assert_eq!(state.borrow().drops,0);assert_ne!(state.borrow().regs[0x14/4]&1,0);
}
#[test]
fn failed_initial_enable_is_disabled_before_releasing_pages() {
    let (bus,state)=model();state.borrow_mut().no_ready=true;
    assert!(matches!(Controller::initialize(bus),Err(Error::Timeout)));
    assert_eq!(state.borrow().drops,1);assert_eq!(state.borrow().regs[0x14/4],0);
}
#[test]
fn initial_running_controller_must_stop_before_queue_memory_is_touched() {
    for invalid_cap in [false,true] {
        let (bus,state)=model();{
            let mut s=state.borrow_mut();s.regs[0x14/4]=1;s.regs[0x1c/4]=1;s.no_stop=true;
            if invalid_cap{s.regs[1]=0;}
        }
        assert!(matches!(Controller::initialize(bus),Err(Error::Controller|Error::Unsupported)));
        let s=state.borrow();assert_eq!(s.drops,0);
        assert!(s.memory.iter().all(|&b|b==0xa5));assert!(!s.events.contains(&"enable"));
        assert!(!s.events.contains(&"submit"));
    }
}
#[test]
fn firmware_enabled_controller_is_reset_before_admin_publication() {
    let (bus,state)=model();{
        let mut s=state.borrow_mut();s.regs[0x14/4]=1;s.regs[0x1c/4]=1;
    }
    let mut c=Controller::initialize(bus).unwrap();assert_eq!(state.borrow().events[0],"disable");
    assert_eq!(c.identify_controller().unwrap(),[1;PAGE]);c.shutdown().unwrap();drop(c);
    assert_eq!(state.borrow().drops,1);
}
#[test]
fn validated_identify_uses_actual_commands_and_sparse_namespace_cursor() {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();state.borrow_mut().identify_valid=true;
    let info=c.controller_info().unwrap();assert_eq!(info.namespace_count,9);assert_eq!(info.max_transfer_bytes,Some(128*1024));
    assert_eq!(c.active_namespaces(0).unwrap().ids(),&[1,9]);
    assert_eq!(c.active_namespaces(1).unwrap().ids(),&[9]);
    assert!(c.active_namespaces(9).unwrap().ids().is_empty());
    assert_eq!(c.namespace_info(1).unwrap().sectors(),1024);
    let n=c.namespace_info(9).unwrap();assert_eq!((n.id(),n.block_bytes(),n.sectors()),(9,4096,8192));
    let count=state.borrow().commands.len();assert!(c.active_namespaces(u32::MAX).is_err());
    assert_eq!(state.borrow().commands.len(),count);c.shutdown().unwrap();
}
#[test]
fn io_creation_negotiates_counts_then_publishes_cq_before_sq() {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();state.borrow_mut().identify_valid=true;
    assert_eq!(c.configure_io().unwrap().namespace_count,9);
    {let s=state.borrow();assert!(s.cq_created&&s.sq_created);
        assert_eq!(s.commands.iter().map(|c|c[0]).collect::<Vec<_>>(),[6,9,5,1]);
        assert!(s.memory[3*PAGE..].iter().all(|&b|b==0));}
    assert_eq!(c.configure_io(),Err(Error::Busy));assert_eq!(state.borrow().commands.len(),4);
    c.shutdown().unwrap();drop(c);assert_eq!(state.borrow().drops,1);
}
#[test]
fn partial_io_creation_is_terminal_and_pages_survive_until_reset() {
    for opcode in [9,5,1] {
        let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();{
            let mut s=state.borrow_mut();s.identify_valid=true;s.fail_opcode=Some(opcode);
        }
        assert!(c.configure_io().is_err());let count=state.borrow().commands.len();
        assert_eq!(c.configure_io(),Err(Error::Controller));assert_eq!(state.borrow().commands.len(),count);
        assert!(!state.borrow().sq_created);assert_eq!(state.borrow().cq_created,opcode==1);
        assert_eq!(state.borrow().drops,0);drop(c);assert_eq!(state.borrow().drops,1);
    }
}
#[test]
fn failed_partial_io_creation_and_failed_reset_quarantine_all_pages() {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();{
        let mut s=state.borrow_mut();s.identify_valid=true;s.fail_opcode=Some(1);s.no_stop=true;
    }
    assert_eq!(c.configure_io(),Err(Error::Controller));drop(c);
    assert!(state.borrow().cq_created);assert_eq!(state.borrow().drops,0);
}
fn io_model()->(Controller<Model>,Rc<RefCell<State>>,aluminos_nvme::identify::Namespace) {
    let (bus,state)=model();let mut c=Controller::initialize(bus).unwrap();state.borrow_mut().identify_valid=true;
    c.configure_io().unwrap();let ns=c.namespace_info(1).unwrap();(c,state,ns)
}
#[test]
fn io_reads_writes_and_flush_wrap_real_wire_queues() {
    use aluminos_nvme::controller::Operation;
    let (mut c,state,ns)=io_model();
    for cycle in 0..80u8 {
        let mut source=vec![cycle;8192];c.submit_write(&ns,16,&source).unwrap();source.fill(0xff);
        let write=c.poll_io().unwrap().unwrap();assert_eq!((write.operation,write.status,write.sector,write.bytes),(Operation::Write,0,16,8192));
        c.submit_flush(&ns).unwrap();assert_eq!(c.poll_io().unwrap().unwrap().operation,Operation::Flush);
        c.submit_read(&ns,16,16).unwrap();let read=c.poll_io().unwrap().unwrap();
        assert_eq!((read.namespace,read.operation,read.status),(1,Operation::Read,0));assert_eq!(read.data,vec![cycle;8192]);
        assert_eq!(c.pending_io(),0);assert!(c.poll_io().unwrap().is_none());
    }
    assert_eq!(state.borrow().transfers, [(Operation::Write,8192),(Operation::Read,8192)].repeat(80));
    assert_eq!(state.borrow().flushes,80);c.shutdown().unwrap();
}
#[test]
fn pending_large_transfers_keep_independent_prp_lists() {
    let (mut controller, state, ns) = io_model();
    state.borrow_mut().io_delay = true;
    let max = controller.max_transfer_bytes().unwrap();
    let first = vec![0x16; max];
    let second = vec![0xb2; 2 * PAGE + 512];
    let second_sector = (max / 512) as u64;
    controller.submit_write(&ns, 0, &first).unwrap();
    controller.submit_write(&ns, second_sector, &second).unwrap();
    for index in [1, 0] {
        state.borrow_mut().complete_io(index);
        assert_eq!(controller.poll_io().unwrap().unwrap().status, 0);
    }
    state.borrow_mut().io_delay = false;
    for (sector, data) in [(0, first), (second_sector, second)] {
        controller.submit_read(&ns, sector, (data.len() / 512) as u32).unwrap();
        assert_eq!(controller.poll_io().unwrap().unwrap().data, data);
    }
    controller.shutdown().unwrap();
}
#[test]
fn concurrent_namespaces_keep_dma_and_out_of_order_receipts_independent() {
    let (mut c,state,ns)=io_model();let other=c.namespace_info(9).unwrap();state.borrow_mut().io_delay=true;
    c.submit_write(&ns,0,&[1;4096]).unwrap();c.submit_write(&ns,8,&[2;4096]).unwrap();
    c.submit_write(&other,0,&[3;8192]).unwrap();c.submit_write(&other,16,&[4;4096]).unwrap();
    let extra = c.io_queue_depth() - 4;
    for i in 0..extra { c.submit_read(&ns, 64 + i as u64, 1).unwrap(); }
    assert_eq!(c.pending_io(),c.io_queue_depth());assert_eq!(c.submit_read(&ns,256,1),Err(Error::Busy));
    assert_eq!(c.submit_flush(&ns),Err(Error::Busy));assert_eq!(state.borrow().io_commands.len(),c.io_queue_depth());
    for i in (0..extra).rev() {
        let index=state.borrow().io_pending.len()-1;state.borrow_mut().complete_io(index);
        let result=c.poll_io().unwrap().unwrap();assert_eq!((result.namespace,result.sector,result.status),(1,64 + i as u64,0));
    }
    for (nsid,sector) in [(9,16),(9,0),(1,8),(1,0)] {
        let index=state.borrow().io_pending.len()-1;state.borrow_mut().complete_io(index);
        let result=c.poll_io().unwrap().unwrap();assert_eq!((result.namespace,result.sector,result.status),(nsid,sector,0));
    }
    state.borrow_mut().io_delay=false;c.submit_read(&other,0,16).unwrap();assert_eq!(c.poll_io().unwrap().unwrap().data,vec![3;8192]);
    c.submit_read(&ns,0,16).unwrap();let read=c.poll_io().unwrap().unwrap();
    assert_eq!(&read.data[..4096],&[1;4096]);assert_eq!(&read.data[4096..],&[2;4096]);
}
#[test]
fn invalid_or_overlapping_io_never_publishes_and_flush_is_a_barrier() {
    let (mut c,state,ns)=io_model();let other=c.namespace_info(9).unwrap();
    let max_sectors = (c.max_transfer_bytes().unwrap() / 512) as u32;
    for (sector,count) in [(0,0),(1024,1),(u64::MAX,1),(0,max_sectors+1)] {assert_eq!(c.submit_read(&ns,sector,count),Err(Error::Bounds));}
    assert_eq!(c.submit_read(&other,1,8),Err(Error::Bounds));
    assert_eq!(c.submit_write(&ns,0,&[0;513]),Err(Error::Bounds));assert!(state.borrow().io_commands.is_empty());
    c.submit_read(&ns,2,8).unwrap();assert_eq!(c.submit_write(&ns,9,&[0;512]),Err(Error::Busy));
    // Flush is allowed while only reads are pending, and reads are allowed while flush is pending.
    c.submit_flush(&ns).unwrap();
    assert_eq!(c.submit_write(&ns,20,&[0;512]),Err(Error::Busy));
    assert_eq!(c.submit_flush(&ns),Err(Error::Busy));
    c.submit_read(&ns,20,1).unwrap();
    for _ in 0..3 { c.poll_io().unwrap().unwrap(); }
    // Flush is rejected while a write is pending.
    c.submit_write(&ns,20,&[0;512]).unwrap();
    assert_eq!(c.submit_flush(&ns),Err(Error::Busy));
    c.poll_io().unwrap().unwrap();
}
#[test]
fn io_device_error_does_not_return_stale_read_payload_and_can_be_followed_by_new_io() {
    let (mut c,state,ns)=io_model();state.borrow_mut().io_status=0x4001;
    c.submit_read(&ns,0,1).unwrap();let receipt=c.poll_io().unwrap().unwrap();
    assert!(state.borrow().transfers.is_empty());
    assert_eq!(receipt.status,0x4001);assert!(receipt.data.is_empty());assert_eq!(c.pending_io(),0);
    state.borrow_mut().io_status=0;c.submit_read(&ns,0,1).unwrap();assert_eq!(c.poll_io().unwrap().unwrap().data,vec![0;512]);
}
#[test]
fn malformed_io_and_uncertain_doorbells_retain_requests_until_reset() {
    for kind in 0..3 {
        let (mut c,state,ns)=io_model();{
            let mut s=state.borrow_mut();s.io_bad_cid=kind==0;s.io_ack_error=kind==1;s.io_doorbell_error=kind==2;
        }
        let submitted=c.submit_write(&ns,0,&[0x55;512]);
        if kind==2 {assert_eq!(submitted,Err(Error::Controller));}
        else {submitted.unwrap();assert_eq!(c.poll_io(),Err(if kind==0{Error::Completion}else{Error::Controller}));}
        assert_eq!(c.pending_io(),1);assert_eq!(c.submit_read(&ns,8,1),Err(Error::Controller));
        assert_eq!(state.borrow().io_commands.len(),1);drop(c);assert_eq!(state.borrow().drops,1);
    }
}
#[test]
fn io_timeout_is_terminal_without_replay_or_payload_reuse() {
    let (mut c,state,ns)=io_model();state.borrow_mut().io_delay=true;
    c.submit_write(&ns,0,&[0x5a;512]).unwrap();
    for _ in 0..10100 {if c.poll_io()==Err(Error::Timeout){break;}}
    assert_eq!(c.poll_io(),Err(Error::Controller));assert_eq!(c.pending_io(),1);
    assert_eq!(c.submit_flush(&ns),Err(Error::Controller));assert_eq!(state.borrow().io_commands.len(),1);
    state.borrow_mut().no_stop=true;drop(c);assert_eq!(state.borrow().drops,0);
}

#[test]
fn common_block_adapter_preserves_4k_neighbors_at_every_sector_offset() {
    use aluminos_block::{BlockDevice,Completion,Error as BlockError};
    let (c,state,_)=io_model();
    state.borrow_mut().disks.insert(9,vec![0xa7;1024*4096]);
    let mut disk=aluminos_nvme::block::Device::new(c,9).unwrap();
    assert_eq!(disk.geometry().sectors,8192);assert_eq!(disk.queue_depth(),15);
    assert_eq!(disk.max_transfer_sectors(),249);
    for sector in 0..16u64 {
        for count in 1..=9u32 {
            let before=state.borrow().disks[&9].clone();
            let mut payload=vec![(sector as u8).wrapping_add(count as u8);count as usize*512];
            let expected=payload.clone();disk.try_write(sector,&payload).unwrap();payload.fill(0xee);
            assert_eq!(disk.try_flush(),Err(BlockError::Busy));
            if sector % 8 != 0 || count % 8 != 0 {
                assert_eq!(disk.try_read(64,1),Err(BlockError::Busy));
            }
            let mut done=None;
            for _ in 0..3 {if let Some(c)=disk.poll().unwrap(){done=Some(c);break;}}
            assert_eq!(done,Some(Completion::Write{sector,sectors:count}));
            let start=sector as usize*512;let end=start+expected.len();
            {let s=state.borrow();let bytes=&s.disks[&9];assert_eq!(&bytes[..start],&before[..start]);
                assert_eq!(&bytes[start..end],&expected);assert_eq!(&bytes[end..],&before[end..]);}
            disk.try_read(sector,count).unwrap();
            let Completion::Read{sector:original,data}=disk.poll().unwrap().unwrap() else{panic!()};
            assert_eq!(original,sector);assert_eq!(data.as_ref(),expected);
        }
    }
    disk.try_write(8191,&[0x55;512]).unwrap();assert!(disk.poll().unwrap().is_none());
    assert_eq!(disk.poll().unwrap(),Some(Completion::Write{sector:8191,sectors:1}));
    let commands=state.borrow().io_commands.len();
    for (sector,count) in [(8191,2),(8192,1),(u64::MAX,1),(0,0),(0,250)] {
        assert_eq!(disk.try_read(sector,count),Err(BlockError::Bounds));
    }
    assert_eq!(state.borrow().io_commands.len(),commands);
    disk.try_flush().unwrap();assert_eq!(disk.poll().unwrap(),Some(Completion::Flush));
    disk.shutdown().unwrap();assert_eq!(disk.try_read(0,1),Err(BlockError::Device));
}

#[test]
fn common_block_512_adapter_keeps_concurrency_and_original_receipts() {
    use aluminos_block::{BlockDevice,Completion,Error as BlockError};
    let (c,state,_)=io_model();let mut disk=aluminos_nvme::block::Device::new(c,1).unwrap();
    let depth=disk.queue_depth();
    assert_eq!(depth,15);assert_eq!(disk.max_transfer_sectors(),256);
    state.borrow_mut().io_delay=true;
    for sector in 0..depth as u64 {disk.try_write(sector,&[sector as u8;512]).unwrap();}
    assert_eq!(disk.try_read(depth as u64 + 8,1),Err(BlockError::Busy));
    for sector in (0..depth as u64).rev() {
        let index=state.borrow().io_pending.len()-1;state.borrow_mut().complete_io(index);
        assert_eq!(disk.poll().unwrap(),Some(Completion::Write{sector,sectors:1}));
    }
    state.borrow_mut().io_delay=false;disk.try_read(0,4).unwrap();
    let Completion::Read{data,..}=disk.poll().unwrap().unwrap() else{panic!()};
    for sector in 0..4usize {assert_eq!(&data[sector*512..(sector+1)*512],&[sector as u8;512]);}
}

#[test]
fn failed_rmw_never_reports_success_replays_or_leaves_adapter_usable() {
    use aluminos_block::{BlockDevice,Error as BlockError};
    for fail_write in [false,true] {
        let (c,state,_)=io_model();let mut disk=aluminos_nvme::block::Device::new(c,9).unwrap();
        state.borrow_mut().io_delay=true;disk.try_write(7,&[0x44;1024]).unwrap();
        if fail_write {
            state.borrow_mut().complete_io(0);assert!(disk.poll().unwrap().is_none());
            assert_eq!(state.borrow().io_commands.len(),2);
        }
        {let mut s=state.borrow_mut();s.io_status=1;s.complete_io(0);}
        assert_eq!(disk.poll(),Err(BlockError::Device));let commands=state.borrow().io_commands.len();
        assert_eq!(disk.try_read(0,1),Err(BlockError::Device));assert_eq!(disk.try_flush(),Err(BlockError::Device));
        assert_eq!(disk.poll(),Err(BlockError::Device));assert_eq!(state.borrow().io_commands.len(),commands);
        assert!(state.borrow().disks[&9].iter().all(|&b|b==0));
    }
}

#[test]
fn cancel_fences_pending_dma_and_restart_does_not_replay_writes() {
    use aluminos_nvme::controller::Operation;
    let (mut c,state,ns)=io_model();state.borrow_mut().io_delay=true;
    c.submit_write(&ns,1,&[0x44;512]).unwrap();c.submit_read(&ns,8,1).unwrap();
    assert_eq!(c.restart_io(),Err(Error::Busy));
    let cancelled=c.cancel_all().unwrap();
    assert_eq!(cancelled.iter().flatten().count(),2);
    let write=cancelled[0].unwrap();assert_eq!((write.namespace,write.sector,write.bytes,write.operation),(1,1,512,Operation::Write));
    assert_eq!(c.pending_io(),0);assert!(state.borrow().io_pending.is_empty());
    assert_eq!(state.borrow().regs[0x14/4]&1,0);
    assert_eq!(c.submit_read(&ns,0,1),Err(Error::Controller));
    let commands=state.borrow().io_commands.len();
    c.restart_io().unwrap();assert_eq!(state.borrow().io_commands.len(),commands);
    let ns=c.namespace_info(1).unwrap();state.borrow_mut().io_delay=false;
    c.submit_read(&ns,1,1).unwrap();assert_eq!(c.poll_io().unwrap().unwrap().data,vec![0;512]);
    c.submit_write(&ns,1,&[0x77;512]).unwrap();c.poll_io().unwrap().unwrap();
    c.submit_read(&ns,1,1).unwrap();assert_eq!(c.poll_io().unwrap().unwrap().data,vec![0x77;512]);
    c.shutdown().unwrap();drop(c);assert_eq!(state.borrow().drops,1);
}

#[test]
fn failed_cancel_retains_memory_and_can_be_retried_after_device_recovers() {
    let (mut c,state,ns)=io_model();state.borrow_mut().io_delay=true;
    c.submit_write(&ns,0,&[0xab;512]).unwrap();state.borrow_mut().no_stop=true;
    let before=state.borrow().memory.clone();
    assert_eq!(c.cancel_all(),Err(Error::Controller));assert_eq!(c.pending_io(),1);
    assert_eq!(c.restart_io(),Err(Error::Busy));assert_eq!(state.borrow().memory,before);
    assert_eq!(state.borrow().io_pending.len(),1);assert_eq!(state.borrow().drops,0);
    state.borrow_mut().no_stop=false;assert_eq!(c.cancel_all().unwrap().iter().flatten().count(),1);
    c.restart_io().unwrap();assert_eq!(state.borrow().io_commands.len(),1);
    c.shutdown().unwrap();
}

#[test]
fn already_completed_write_cancel_is_uncertain_and_no_stale_completion_survives_reset() {
    let (mut c,state,ns)=io_model();c.submit_write(&ns,2,&[0x55;512]).unwrap();
    assert!(state.borrow().io_pending.is_empty());assert_eq!(&state.borrow().disks[&1][1024..1536],&[0x55;512]);
    assert_eq!(c.cancel_all().unwrap().iter().flatten().count(),1);
    c.restart_io().unwrap();assert_eq!(c.poll_io().unwrap(),None);
    c.submit_read(&ns,2,1).unwrap();assert_eq!(c.poll_io().unwrap().unwrap().data,vec![0x55;512]);
}

#[test]
fn recovery_after_timeout_or_bad_completion_requires_cancel_before_reuse() {
    for timeout in [false,true] {
        let (mut c,state,ns)=io_model();{
            let mut s=state.borrow_mut();s.io_delay=timeout;s.io_bad_cid=!timeout;
        }
        c.submit_read(&ns,0,1).unwrap();
        if timeout {for _ in 0..10100 {if c.poll_io()==Err(Error::Timeout){break;}}}
        else {assert_eq!(c.poll_io(),Err(Error::Completion));}
        assert_eq!(c.restart_io(),Err(Error::Busy));
        assert_eq!(c.cancel_all().unwrap().iter().flatten().count(),1);
        {let mut s=state.borrow_mut();s.io_delay=false;s.io_bad_cid=false;}
        c.restart_io().unwrap();c.submit_read(&ns,0,1).unwrap();
        assert_eq!(c.poll_io().unwrap().unwrap().data,vec![0;512]);
    }
}

#[test]
fn partial_rmw_can_be_cancelled_at_either_stage_without_replay() {
    use aluminos_block::{BlockDevice,Completion};
    for write_started in [false,true] {
        let (c,state,_)=io_model();let mut disk=aluminos_nvme::block::Device::new(c,9).unwrap();
        state.borrow_mut().io_delay=true;disk.try_write(7,&[0x99;1024]).unwrap();
        if write_started {state.borrow_mut().complete_io(0);assert!(disk.poll().unwrap().is_none());}
        disk.cancel_all().unwrap();let count=state.borrow().io_commands.len();
        disk.restart().unwrap();assert_eq!(state.borrow().io_commands.len(),count);
        state.borrow_mut().io_delay=false;disk.try_read(7,2).unwrap();
        let Completion::Read{sector,data}=disk.poll().unwrap().unwrap() else{panic!()};
        assert_eq!(sector,7);assert_eq!(data.as_ref(),&[0;1024]);disk.shutdown().unwrap();
    }
}

#[test]
fn delayed_poll_acquires_ready_completions_before_deadline_failure() {
    let (mut c,state,ns)=io_model();
    // Advance model time via many independent completed requests while one
    // earlier request stays pending. A ready CQ entry remains authoritative.
    state.borrow_mut().io_delay=true;c.submit_read(&ns,0,1).unwrap();
    for _ in 0..1100 {
        c.submit_read(&ns,8,1).unwrap();state.borrow_mut().complete_io(1);
        assert_eq!(c.poll_io().unwrap().unwrap().sector,8);
    }
    state.borrow_mut().complete_io(0);assert_eq!(c.poll_io().unwrap().unwrap().sector,0);
    assert_eq!(c.poll_io().unwrap(),None);
}

#[test]
fn failed_enable_with_unaccepted_disable_does_not_free_dma_on_rdy_zero() {
    let (bus,state)=model();{let mut s=state.borrow_mut();s.no_ready=true;s.no_stop=true;}
    assert!(matches!(Controller::initialize(bus),Err(Error::Timeout)));
    assert_eq!(state.borrow().regs[0x1c/4],0);assert_ne!(state.borrow().regs[0x14/4]&1,0);
    assert_eq!(state.borrow().drops,0);
}

#[test]
fn failed_restart_requires_another_fence_and_retains_dma_if_reset_fails() {
    let (mut c,state,ns)=io_model();c.cancel_all().unwrap();
    {let mut s=state.borrow_mut();s.fail_opcode=Some(1);s.no_stop=true;}
    assert_eq!(c.restart_io(),Err(Error::Controller));
    assert!(state.borrow().cq_created);assert!(!state.borrow().sq_created);
    assert_eq!(c.submit_read(&ns,0,1),Err(Error::Controller));
    let commands=state.borrow().commands.len();
    assert_eq!(c.restart_io(),Err(Error::Busy));assert_eq!(state.borrow().commands.len(),commands);
    assert_eq!(c.cancel_all(),Err(Error::Controller));drop(c);assert_eq!(state.borrow().drops,0);
}

#[test]
fn readonly_admission_and_changed_namespace_after_restart_fail_before_data_commands() {
    use aluminos_block::{BlockDevice,Error as BlockError};
    for nsid in [1,9] {
        let (c,state,_)=io_model();state.borrow_mut().namespace_read_only=true;
        let mut disk=aluminos_nvme::block::Device::new(c,nsid).unwrap();
        assert!(disk.geometry().read_only);
        assert_eq!(disk.try_write(1,&[1;512]),Err(BlockError::ReadOnly));
        assert!(state.borrow().io_commands.is_empty());
        disk.try_read(1,1).unwrap();assert!(disk.poll().unwrap().is_some());
        disk.cancel_all().unwrap();state.borrow_mut().namespace_read_only=false;
        assert_eq!(disk.restart(),Err(BlockError::Unsupported));
        let count=state.borrow().io_commands.len();
        assert_eq!(disk.try_write(1,&[2;512]),Err(BlockError::Device));
        assert_eq!(disk.try_read(1,1),Err(BlockError::Device));
        assert_eq!(state.borrow().io_commands.len(),count);
        disk.cancel_all().unwrap();state.borrow_mut().namespace_read_only=true;
        disk.restart().unwrap();disk.try_read(1,1).unwrap();assert!(disk.poll().unwrap().is_some());
        disk.shutdown().unwrap();
    }
}

#[test]
fn irq_wait_is_nonconsuming_and_rechecks_completion_or_expired_deadline() {
    let (mut c,state,ns)=io_model();
    assert_eq!(c.prepare_wait(),Err(Error::Unsupported));
    assert_eq!(c.enable_interrupts(false),Err(Error::Busy));
    c.cancel_all().unwrap();c.enable_interrupts(false).unwrap();c.restart_io().unwrap();
    assert_eq!(c.enable_interrupts(false),Err(Error::Busy));
    assert_eq!(c.wait_deadline().unwrap(),None);assert!(!c.prepare_wait().unwrap());
    state.borrow_mut().io_delay=true;c.submit_read(&ns,0,1).unwrap();
    assert!(c.wait_deadline().unwrap().is_some());assert!(!c.prepare_wait().unwrap());
    // Completion races the idle boundary: repeated rechecks do not consume it.
    state.borrow_mut().complete_io(0);
    assert!(c.prepare_wait().unwrap());assert!(c.prepare_wait().unwrap());assert_eq!(c.pending_io(),1);
    assert_eq!(c.poll_io().unwrap().unwrap().sector,0);assert!(!c.prepare_wait().unwrap());
    c.submit_read(&ns,8,1).unwrap();
    for _ in 0..10100 {if c.prepare_wait().unwrap(){break;}}
    assert!(c.prepare_wait().unwrap());assert_eq!(c.poll_io(),Err(Error::Timeout));
    c.cancel_all().unwrap();c.restart_io().unwrap();assert!(!c.prepare_wait().unwrap());
    assert_eq!(state.borrow().events.iter().filter(|&&e|e=="irq-enable").count(),1);
}

#[test]
fn irq_configuration_failure_never_allows_sleep_or_new_requests() {
    let (mut c,state,ns)=io_model();c.cancel_all().unwrap();assert_eq!(c.enable_interrupts(true),Err(Error::Controller));
    assert_eq!(c.prepare_wait(),Err(Error::Controller));assert_eq!(c.submit_read(&ns,0,1),Err(Error::Controller));
    assert!(state.borrow().io_commands.is_empty());drop(c);
    assert_eq!(state.borrow().drops,1);
}

#[test]
fn interrupt_mode_change_requires_reset_and_queue_creation_follows_route_install() {
    let (mut c,state,ns)=io_model();state.borrow_mut().io_delay=true;
    c.submit_read(&ns,0,1).unwrap();assert_eq!(c.enable_interrupts(false),Err(Error::Busy));
    assert!(!state.borrow().events.contains(&"irq-enable"));
    c.cancel_all().unwrap();c.enable_interrupts(false).unwrap();
    {let s=state.borrow();assert!(!s.cq_created && !s.sq_created);assert_eq!(s.regs[0x14/4]&1,0);}
    c.restart_io().unwrap();
    let s=state.borrow();let irq=s.events.iter().rposition(|&e|e=="irq-enable").unwrap();
    let enable=s.events.iter().rposition(|&e|e=="enable").unwrap();assert!(irq<enable);
    assert!(s.cq_created && s.sq_created);
}

#[test]
fn borrowed_block_clients_reuse_idle_controller_but_fence_abandoned_rmw() {
    use aluminos_block::BlockDevice;
    let (mut c,state,ns)=io_model();
    {
        let mut disk=aluminos_nvme::block::Device::borrow(&mut c,9).unwrap();
        disk.try_write(7,&[0x6d;1024]).unwrap();assert!(disk.poll().unwrap().is_none());
        assert!(disk.poll().unwrap().is_some());
    }
    assert_eq!(state.borrow().regs[0x14/4]&1,1);assert_eq!(c.pending_io(),0);
    c.submit_read(&ns,0,1).unwrap();c.poll_io().unwrap().unwrap();
    state.borrow_mut().io_delay=true;
    {
        let mut disk=aluminos_nvme::block::Device::borrow(&mut c,9).unwrap();disk.try_write(15,&[0xbb;512]).unwrap();
    }
    assert_eq!(state.borrow().regs[0x14/4]&1,0);assert_eq!(c.pending_io(),0);
    assert_eq!(c.submit_read(&ns,0,1),Err(Error::Controller));
    c.restart_io().unwrap();state.borrow_mut().io_delay=false;
    let ns9=c.namespace_info(9).unwrap();c.submit_read(&ns9,0,16).unwrap();let data=c.poll_io().unwrap().unwrap().data;
    assert_eq!(&data[7*512..9*512],&[0x6d;1024]);assert_eq!(&data[15*512..],&[0;512]);
}

#[test]
fn failed_borrowed_view_cancellation_keeps_parent_poisoned_and_dma_owned() {
    use aluminos_block::BlockDevice;
    let (mut c,state,ns)=io_model();state.borrow_mut().io_delay=true;
    {
        let mut disk=aluminos_nvme::block::Device::borrow(&mut c,1).unwrap();disk.try_write(0,&[0x11;512]).unwrap();
        state.borrow_mut().no_stop=true;
    }
    assert_eq!(c.pending_io(),1);assert_eq!(c.submit_read(&ns,8,1),Err(Error::Controller));
    assert_eq!(state.borrow().io_pending.len(),1);drop(c);assert_eq!(state.borrow().drops,0);
}

#[test]
fn apst_is_programmed_when_supported_and_rejection_is_non_fatal() {
    let state=Rc::new(RefCell::new(State::new()));
    state.borrow_mut().identify_valid=true;
    state.borrow_mut().identify_apst=true;
    let mut c=Controller::initialize(Model{state:state.clone(),clock:Cell::new(0)}).unwrap();
    c.configure_io().unwrap();
    assert_eq!(c.apst_deepest_ps(), Some(3));
    let table=state.borrow().apst_table.expect("APST table written");
    let ps0=u64::from_le_bytes(table[0..8].try_into().unwrap());
    assert_eq!((ps0 >> 3) & 0x1f, 3);
    assert_eq!((ps0 >> 8) & 0xff_ffff, 250);

    // Controller declining APST feature with non-zero completion status must still bring I/O online.
    let state2=Rc::new(RefCell::new(State::new()));
    state2.borrow_mut().identify_valid=true;
    state2.borrow_mut().identify_apst=true;
    state2.borrow_mut().apst_reject=true;
    let mut c2=Controller::initialize(Model{state:state2.clone(),clock:Cell::new(0)}).unwrap();
    c2.configure_io().unwrap();
    assert_eq!(c2.apst_deepest_ps(), None);
    assert_eq!(c2.io_queue_depth(), 15);
}

#[test]
fn block_device_enable_interrupts_requires_idle_and_arms_prepare_wait() {
    use aluminos_block::{BlockDevice, Error as BlockError};
    let (c, state, _) = io_model();
    let mut disk = aluminos_nvme::block::Device::new(c, 1).unwrap();
    // Before enabling interrupts, prepare_wait reports Unsupported.
    assert_eq!(disk.prepare_wait(), Err(BlockError::Unsupported));

    // Busy device rejects enable_interrupts without disturbing the in-flight read.
    state.borrow_mut().io_delay = true;
    disk.try_read(0, 1).unwrap();
    assert_eq!(disk.enable_interrupts(false), Err(BlockError::Busy));
    assert_eq!(disk.poll().unwrap(), None);
    state.borrow_mut().complete_io(0);
    assert!(disk.poll().unwrap().is_some());

    // Idle device activates interrupts, restarts I/O queues with IEN=1, and arms prepare_wait.
    disk.enable_interrupts(false).unwrap();
    disk.try_read(0, 1).unwrap();
    assert_eq!(disk.prepare_wait(), Ok(false));
    state.borrow_mut().complete_io(0);
    assert_eq!(disk.prepare_wait(), Ok(true));
    assert!(disk.poll().unwrap().is_some());
}

#[test]
fn qd64_size_class_slots_and_demand_reservation() {
    use aluminos_block::IoClass;
    let state = Rc::new(RefCell::new(State::new()));
    state.borrow_mut().regs[0] = 127; // 128 queue entries -> 64 tags
    state.borrow_mut().identify_valid = true;
    state.borrow_mut().io_delay = true;
    let mut c = Controller::initialize(Model { state: state.clone(), clock: Cell::new(0) }).unwrap();
    c.configure_io().unwrap();
    assert_eq!(c.io_queue_depth(), IO_SLOTS);
    let ns = c.namespace_info(1).unwrap();

    // Submit 64 concurrent small (4 KiB) reads: first 48 use small slots, next 16 spill to large slots.
    c.set_io_class(IoClass::Demand);
    for i in 0..IO_SLOTS {
        c.submit_read(&ns, i as u64 * 8, 8).unwrap();
    }
    assert_eq!(c.pending_io(), IO_SLOTS);
    assert_eq!(c.submit_read(&ns, 900, 1), Err(Error::Busy));
    {
        let s = state.borrow();
        let small_count = s.io_commands.iter().filter(|cmd| {
            let first = u64::from_le_bytes(cmd[24..32].try_into().unwrap());
            (first - BASE) as usize >= PAYLOAD_SMALL
        }).count();
        let large_count = s.io_commands.len() - small_count;
        assert_eq!(small_count, IO_SMALL_SLOTS);
        assert_eq!(large_count, IO_LARGE_SLOTS);
    }
    // Complete all 64 out of order (reverse order).
    for _ in 0..IO_SLOTS {
        let last = state.borrow().io_pending.len() - 1;
        state.borrow_mut().complete_io(last);
        assert!(c.poll_io().unwrap().is_some());
    }
    assert_eq!(c.pending_io(), 0);

    // Demand large-slot reservation: Async can use at most IO_LARGE_SLOTS - 2 large slots,
    // while Demand can still claim the final 2 reserved large slots.
    // Namespace 9 has 1024 x 4 KiB = 4 MiB (8192 sectors), easily holding 16 x 128 KiB reads.
    let ns9 = c.namespace_info(9).unwrap();
    c.set_io_class(IoClass::Async);
    for i in 0..(IO_LARGE_SLOTS - 2) {
        c.submit_read(&ns9, (i * 256) as u64, 256).unwrap(); // 128 KiB > 64 KiB -> large slot
    }
    assert_eq!(c.submit_read(&ns9, 4096, 256), Err(Error::Busy)); // Async cannot take reserved large slot
    c.set_io_class(IoClass::Demand);
    c.submit_read(&ns9, 4096, 256).unwrap();
    c.submit_read(&ns9, 4352, 256).unwrap();
    assert_eq!(c.submit_read(&ns9, 4608, 256), Err(Error::Busy)); // All 16 large slots full
    for _ in 0..IO_LARGE_SLOTS {
        state.borrow_mut().complete_io(0);
        assert!(c.poll_io().unwrap().is_some());
    }
    assert_eq!(c.pending_io(), 0);

    // Demand tag reservation: Async stops 4 tags before queue full, Demand fills the final 4.
    c.set_io_class(IoClass::Async);
    for i in 0..(IO_SLOTS - 4) {
        c.submit_read(&ns, i as u64 * 8, 1).unwrap();
    }
    assert_eq!(c.submit_read(&ns, 900, 1), Err(Error::Busy));
    c.set_io_class(IoClass::Demand);
    for i in 0..4 {
        c.submit_read(&ns, 900 + i * 8, 1).unwrap();
    }
    assert_eq!(c.pending_io(), IO_SLOTS);
    for _ in 0..IO_SLOTS {
        state.borrow_mut().complete_io(0);
        assert!(c.poll_io().unwrap().is_some());
    }
}

#[test]
fn fua_bit_encoded_in_cdw12_and_borrow_admitted_skips_identify() {
    use aluminos_block::BlockDevice;
    let (mut c, state, ns1) = io_model();
    let ns9 = c.namespace_info(9).unwrap();
    let admin_before = state.borrow().commands.len();

    // borrow_admitted on 512B namespace: aligned FUA write sets CDW12 bit 30, zero admin Identify!
    {
        let mut disk = aluminos_nvme::block::Device::borrow_admitted(&mut c, ns1).unwrap();
        assert!(disk.supports_fua());
        disk.try_write(0, &[0x11; 512]).unwrap();
        assert!(disk.poll().unwrap().is_some());
        disk.try_write_fua(2, &[0x22; 512]).unwrap();
        assert!(disk.poll().unwrap().is_some());
    }
    assert_eq!(state.borrow().commands.len(), admin_before, "borrow_admitted must issue no admin command");
    {
        let s = state.borrow();
        let normal_cdw12 = u32::from_le_bytes(s.io_commands[0][48..52].try_into().unwrap());
        let fua_cdw12 = u32::from_le_bytes(s.io_commands[1][48..52].try_into().unwrap());
        assert_eq!(normal_cdw12 & (1 << 30), 0);
        assert_ne!(fua_cdw12 & (1 << 30), 0);
    }

    // borrow_admitted on 4 KiB namespace: unaligned RMW FUA write sets CDW12 bit 30 on write stage.
    {
        let mut disk = aluminos_nvme::block::Device::borrow_admitted(&mut c, ns9).unwrap();
        disk.try_write_fua(1, &[0x33; 512]).unwrap();
        assert!(disk.poll().unwrap().is_none()); // read stage
        assert!(disk.poll().unwrap().is_some()); // FUA write stage
    }
    assert_eq!(state.borrow().commands.len(), admin_before);
    {
        let s = state.borrow();
        let rmw_write_cdw12 = u32::from_le_bytes(s.io_commands.last().unwrap()[48..52].try_into().unwrap());
        assert_ne!(rmw_write_cdw12 & (1 << 30), 0);
    }
}
