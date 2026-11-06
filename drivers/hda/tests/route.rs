use aluminos_hda::{Command,codec::{Widget,Verbs},controller::Fault,route::{Route,hdmi_stereo_packet}};
use std::collections::BTreeMap;
#[derive(Default)]
struct Bus {values:BTreeMap<(u8,u16),u32>,packet:[u8;32],index:usize,corrupt:bool,writes:usize}
impl Verbs for Bus {
    fn execute(&mut self,c:Command)->Result<u32,Fault>{
        let word=c.word();let node=((word>>20)&255) as u8;
        let verb=((word>>8)&0xfff) as u16;let value=(word&255) as u8;
        if word&0xf0000==0x20000 {self.values.insert((node,0xa00),word&65535);return Ok(0);}
        if word&0xf0000==0xa0000{return Ok(*self.values.get(&(node,0xa00)).unwrap_or(&0));}
        match verb {
            0xf00 if value==0xe=>Ok(2),0xf02=>Ok(0x0908),0xf09=>Ok(0xc0000000),0xf2e=>Ok(31),
            0x730=>{self.index=value as usize;Ok(0)},
            0x731=>{self.packet[self.index]=value;self.index=(self.index+1)%32;Ok(0)},
            0xf31=>{let value=self.packet[self.index];self.index=(self.index+1)%32;Ok(u32::from(value)^u32::from(self.corrupt))},
            0x700..=0x7ff=>{self.writes+=1;self.values.insert((node,verb+0x800),u32::from(value));Ok(0)},
            _=>Ok(*self.values.get(&(node,verb)).unwrap_or(&0)),
        }
    }
}
fn widgets()->(Widget,Widget){
    let pin=Widget{codec:0,group:1,node:4,capabilities:0x400300,pcm:0,formats:0,pin_caps:0x10,configuration:0};
    let converter=Widget{node:9,capabilities:0x201,pcm:(1<<6)|(1<<17),formats:1,..pin};(pin,converter)
}
#[test]
fn discovered_selection_and_packet_readback_precede_enabling_output(){
    let mut bus=Bus::default();let (pin,converter)=widgets();
    let route=Route::discover(&mut bus,pin,converter).unwrap();
    let packet=hdmi_stereo_packet();assert_eq!(packet.iter().copied().fold(0u8,u8::wrapping_add),0);
    route.configure(&mut bus,3,&packet).unwrap();
    assert_eq!(bus.values[&(4,0xf01)],1);assert_eq!(bus.values[&(9,0xf06)],0x30);
    assert_eq!(bus.values[&(4,0xf32)],0xc0);assert_eq!(&bus.packet[..14],&packet);
    assert!(bus.packet[14..].iter().all(|&x|x==0));
    route.disable(&mut bus).unwrap();assert_eq!(bus.values[&(9,0xf06)],0);assert_eq!(bus.values[&(4,0xf07)],0);
}
#[test]
fn mismatched_packet_is_not_enabled_and_unsupported_routes_never_write(){
    let (pin,converter)=widgets();let mut bus=Bus::default();
    assert!(Route::discover(&mut bus,pin,Widget{pcm:0,..converter}).is_err());assert_eq!(bus.writes,0);
    let route=Route::discover(&mut bus,pin,converter).unwrap();bus.corrupt=true;
    assert_eq!(route.configure(&mut bus,1,&hdmi_stereo_packet()),Err(Fault::Io));
    assert_eq!(bus.values[&(4,0xf32)],0);assert_eq!(bus.values[&(9,0xf0d)],0);
}
