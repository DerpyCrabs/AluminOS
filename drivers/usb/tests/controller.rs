use aluminos_usb::{Error,Result,controller::{Bus,Controller,MEMORY_BYTES}};
use aluminos_input::{InputSink,Event};
struct Model {regs:Vec<u32>,memory:Vec<u8>,writes:Vec<(usize,u32)>,stuck:bool,event_on_rearm:bool}
impl Model {
    fn new()->Self {
        let mut regs=vec![0;0x4000/4];
        for (o,v) in [(0,0x0100_0040),(4,0x0100_0008),(0x10,1),(0x14,0x2000),(0x18,0x1000),(0x44,1),(0x48,1)] {regs[o/4]=v;}
        Self{regs,memory:vec![0;MEMORY_BYTES],writes:Vec::new(),stuck:false,event_on_rearm:false}
    }
}
impl Bus for Model {
    fn base(&self)->u64{0x100000}
    fn read_reg(&mut self,o:usize)->Result<u32>{self.regs.get(o/4).copied().ok_or(Error::Bounds)}
    fn write_reg(&mut self,o:usize,v:u32)->Result<()> {
        let old=self.regs[o/4];
        self.writes.push((o,v));self.regs[o/4]=v;
        if o==0x1020 {self.regs[o/4]=(v&2)|(old&1&!(v&1));}
        if o==0x1038 && v&8!=0 && self.event_on_rearm {
            self.event_on_rearm=false;
            self.write_word(16,1<<24)?;self.write_word(28,(34<<10)|1)?;
            self.regs[0x1020/4]|=1;
        }
        if o==0x40&&!self.stuck {if v&2!=0{self.regs[o/4]=0;}self.regs[0x44/4]=if v&1!=0{0}else{1};}
        Ok(())
    }
    fn read_word(&mut self,o:usize)->Result<u32>{Ok(u32::from_le_bytes(self.memory[o..o+4].try_into().unwrap()))}
    fn write_word(&mut self,o:usize,v:u32)->Result<()> {self.memory[o..o+4].copy_from_slice(&v.to_le_bytes());Ok(())}
    fn read_bytes(&mut self,o:usize,b:&mut[u8])->Result<()>{b.copy_from_slice(&self.memory[o..o+b.len()]);Ok(())}
    fn write_bytes(&mut self,o:usize,b:&[u8])->Result<()>{self.memory[o..o+b.len()].copy_from_slice(b);Ok(())}
    fn acquire(&mut self){}
    fn publish(&mut self){}
    fn now_ns(&self)->u64{0}
}
#[derive(Default)]struct Sink(Vec<Event>);
#[test]fn enabled_slots_follow_hardware_capacity_with_bounded_dma(){
    for (hardware,expected) in [(1,1),(4,4),(8,8),(10,10),(32,32),(64,32),(255,32)]{
        let mut b=Model::new();b.regs[1]=0x01000000|hardware;
        let mut c=Controller::initialize(b).unwrap();
        assert_eq!(c.bus_mut().regs[0x78/4],expected);c.shutdown().unwrap();
    }
    let mut b=Model::new();b.regs[1]=0x01000000;
    assert!(matches!(Controller::initialize(b),Err(Error::Unsupported)));
}
impl InputSink for Sink{fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
#[test]fn reset_timeout_is_bounded_and_never_starts_dma_rings(){
    let mut b=Model::new();b.stuck=true;b.regs[0x44/4]=0;
    assert!(matches!(Controller::initialize(b),Err(Error::Timeout)));
}
#[test]fn event_arm_recheck_and_normal_stop(){
    let mut c=Controller::initialize(Model::new()).unwrap();
    assert_eq!(c.counts(),(0,0));assert!(!c.prepare_wait().unwrap());
    c.enable_interrupts().unwrap();assert_eq!(c.bus_mut().regs[0x40/4],5);
    c.shutdown().unwrap();assert_eq!(c.bus_mut().regs[0x40/4],0);
    assert_eq!(c.bus_mut().regs[0x44/4]&1,1);
    c.shutdown().unwrap();assert_eq!(c.prepare_wait(),Err(Error::Controller));
}
#[test]fn stale_completion_cannot_reclaim_or_reuse_an_unowned_slot(){
    let mut c=Controller::initialize(Model::new()).unwrap();
    c.bus_mut().write_word(8,1<<24).unwrap();
    c.bus_mut().write_word(12,(32<<10)|(1<<24)|(3<<16)|1).unwrap();
    assert!(c.prepare_wait().unwrap());let mut sink=Sink::default();
    assert_eq!(c.poll(16,&mut sink),Err(Error::Completion));assert_eq!(sink.0,vec![Event::Resynchronize]);
    assert_eq!(c.poll(16,&mut sink),Err(Error::Controller));
    c.shutdown().unwrap();
}
#[test]fn out_of_range_port_event_fails_closed(){
    let mut c=Controller::initialize(Model::new()).unwrap();
    c.bus_mut().write_word(0,2<<24).unwrap();c.bus_mut().write_word(12,(34<<10)|1).unwrap();
    assert_eq!(c.poll(16,&mut Sink::default()),Err(Error::Completion));
}
#[test]fn event_arriving_on_dequeue_rearm_keeps_its_interrupt_pending(){
    let mut c=Controller::initialize(Model::new()).unwrap();c.enable_interrupts().unwrap();
    c.bus_mut().write_word(0,1<<24).unwrap();c.bus_mut().write_word(12,(34<<10)|1).unwrap();
    c.bus_mut().event_on_rearm=true;
    c.poll(1,&mut Sink::default()).unwrap();
    assert_ne!(c.bus_mut().regs[0x1020/4]&1,0);
    assert!(c.prepare_wait().unwrap());
    c.poll(1,&mut Sink::default()).unwrap();
    assert!(!c.prepare_wait().unwrap());
}

#[test]
fn scratchpad_pages_are_published_through_dcbaa_entry_zero() {
    let mut bus = Model::new();
    bus.regs[8 / 4] = 0x1420_0054;
    let mut controller = Controller::initialize(bus).unwrap();
    let bus = controller.bus_mut();
    let dma_base = bus.base();
    let dcbaa = u64::from(bus.regs[0x70 / 4]) - dma_base;
    let array = u64::from(bus.read_word(dcbaa as usize).unwrap()) - dma_base;
    let mut pages = std::collections::BTreeSet::new();
    for index in 0..34 {
        let entry = array as usize + index * 8;
        let page = u64::from(bus.read_word(entry).unwrap()) - dma_base;
        assert_eq!(bus.read_word(entry + 4).unwrap(), 0);
        assert_eq!(page % 4096, 0);
        assert!(page >= array + 4096 && page + 4096 <= MEMORY_BYTES as u64);
        assert!(pages.insert(page));
    }
}
