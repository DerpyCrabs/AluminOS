use aluminos_hda::{Command,codec::{self,Verbs,Widget},controller::Fault};
use std::collections::VecDeque;
struct Script(VecDeque<(u32,u32)>);
impl Verbs for Script {
    fn execute(&mut self,command:Command)->Result<u32,Fault>{
        let (expected,reply)=self.0.pop_front().expect("unexpected command");
        assert_eq!(command.word(),expected);Ok(reply)
    }
}
fn widget()->Widget{Widget{codec:2,group:1,node:8,capabilities:(4<<20)|(1<<8)|(1<<9),pcm:0,formats:0,pin_caps:0,configuration:0}}
fn list(description:u32,words:&[u32])->Script{
    let per_word=if description&128!=0{2}else{4};
    let mut rows=VecDeque::from([(0x208f000e,description)]);
    for (i,&word) in words.iter().enumerate(){rows.push_back((0x208f0200+(i*per_word) as u32,word));}
    Script(rows)
}
#[test]
fn connection_ranges_preserve_selector_indices_and_word_boundaries(){
    let mut bus=list(5,&[0x09860201,12]);
    assert_eq!(codec::connections(&mut bus,&widget()).unwrap().nodes(),&[1,2,3,4,5,6,9,12]);
    assert!(bus.0.is_empty());
    let mut bus=list(0x83,&[0x80060002,9]);
    assert_eq!(codec::connections(&mut bus,&widget()).unwrap().nodes(),&[2,3,4,5,6,9]);
    assert!(bus.0.is_empty());
}
#[test]
fn malformed_ranges_and_unaddressable_nodes_are_rejected(){
    for (description,word) in [(1,0x83),(2,0x8202),(2,0x8102),(1,0),(0x81,256),(0x100,1)] {
        assert!(codec::connections(&mut list(description,&[word]),&widget()).is_err());
    }
    let mut w=widget();w.capabilities=0;
    assert!(codec::connections(&mut Script(VecDeque::new()),&w).unwrap().nodes().is_empty());
}
#[test]
fn enumeration_inherits_converter_formats_and_reads_pin_descriptors(){
    let mut bus=Script(VecDeque::from([
        (0x200f0004,0x10001),(0x201f0005,1),(0x201f000a,0x20040),(0x201f000b,1),(0x201f0004,0x20002),
        (0x202f0009,0x201), // Digital output, inherited formats.
        (0x203f0009,0x400300),(0x203f000c,0x94),(0x203f1c00,0x18560010),
    ]));
    let mut widgets=Vec::new();
    assert_eq!(codec::discover(&mut bus,2,|w|{widgets.push(w);Ok(())}).unwrap(),2);
    assert_eq!((widgets[0].node,widgets[0].pcm,widgets[0].formats),(2,0x20040,1));
    assert!(widgets[0].digital());assert_eq!(widgets[1].configuration,0x18560010);
    assert!(bus.0.is_empty());
}
#[test]
fn enumeration_rejects_ranges_overflowing_or_overlapping_group_nodes(){
    for range in [0xff0002,0x10001,0x0101_0001] {
        let mut bus=Script(VecDeque::from([
            (0x200f0004,0x10001),(0x201f0005,1),(0x201f000a,0),(0x201f000b,0),(0x201f0004,range),
        ]));
        assert!(codec::discover(&mut bus,2,|_|panic!("invalid widget")).is_err());
    }
}
