//! The actual virtio device/ring/decode feeds actual registered Seat policy.
extern crate alloc;
use aluminos_platform_tests::derpl_bridge;
#[path="../../kernel/src/browser_input.rs"]
mod routing;
#[path="../../drivers/virtio/tests/support/mod.rs"]
mod support;
use routing::{Seat,Command};
use aluminos_desktop::{Desktop,WindowId,shell::{Registry,WindowRole,ViewId,AppWindowId}};
use aluminos_input::{Event,InputSink,InputSource,Key,KeyState};
use aluminos_scene::{Rect,Color};
use aluminos_virtio::input::Driver;
use std::{collections::VecDeque,path::Path,process::Command as Process};

struct Route {
    desktop:Desktop,registry:Registry,seat:Seat,queue:VecDeque<Command>,primary:WindowId,
    secondary:AppWindowId,decoded:Vec<Event>,
}
impl InputSink for Route {
    fn batch(&mut self,events:&[Event]) {
        self.decoded.extend_from_slice(events);
        self.seat.batch_registered(&mut self.desktop,&mut self.registry,self.primary,events,&mut self.queue).unwrap();
    }
}
fn fixture()->(Driver<support::Backend,8>,std::rc::Rc<std::cell::RefCell<support::Model>>,Route) {
    let (backend,model)=support::model();
    {
        let mut m=model.borrow_mut();let keys=&mut m.config.iter_mut().find(|(kind,sub,_)|(*kind,*sub)==(0x11,1)).unwrap().2;
        for code in [1,15,42,45,56,100] {keys[code/8]|=1<<(code%8);}
    }
    let driver=Driver::<_,8>::initialize(backend,4).unwrap();
    let mut desktop=Desktop::new(1024,768).unwrap();let color=Color::rgba(1,2,3,255);
    let primary=desktop.add_window(Rect{x:32,y:72,width:960,height:640},color).unwrap();
    let mut registry=Registry::new(3);registry.adopt(&desktop,WindowRole::Browser,primary,ViewId(1),color).unwrap();
    let secondary=registry.create(&mut desktop,WindowRole::Browser,Rect{x:68,y:92,width:820,height:580},color).unwrap();
    let mut seat=Seat::new();seat.enable_shell();let mut queue=VecDeque::new();seat.focus_view(registry.window(secondary),primary,&mut queue);queue.clear();
    (driver,model,Route{desktop,registry,seat,queue,primary,secondary,decoded:Vec::new()})
}
fn raw(driver:&mut Driver<support::Backend,8>,model:&std::rc::Rc<std::cell::RefCell<support::Model>>,route:&mut Route,kind:u16,code:u16,value:i32) {
    {let mut m=model.borrow_mut();m.event(kind,code,value);m.event(0,0,0);}
    driver.poll(8,route).unwrap();
}
#[test]
fn driver_actual_duplicate_down_is_not_repeat_but_up_down_and_value2_cycle() {
    let (mut driver,m,mut route)=fixture();let primary=route.primary;let secondary=route.registry.window(route.secondary).unwrap();
    raw(&mut driver,&m,&mut route,1,56,1);raw(&mut driver,&m,&mut route,1,15,1);
    assert_eq!(route.desktop.focused(),Some(primary));route.decoded.clear();route.queue.clear();
    raw(&mut driver,&m,&mut route,1,15,1);
    assert!(route.decoded.is_empty(),"value1 duplicate must produce no event");assert!(route.queue.is_empty());assert_eq!(route.desktop.focused(),Some(primary));
    raw(&mut driver,&m,&mut route,1,15,0);raw(&mut driver,&m,&mut route,1,15,1);
    assert_eq!(route.decoded,vec![Event::Key{key:Key::Tab,state:KeyState::Released},Event::Key{key:Key::Tab,state:KeyState::Pressed}]);
    assert_eq!(route.desktop.focused(),Some(secondary));route.decoded.clear();
    raw(&mut driver,&m,&mut route,1,15,2);
    assert_eq!(route.decoded,vec![Event::Key{key:Key::Tab,state:KeyState::Repeat}]);assert_eq!(route.desktop.focused(),Some(primary));
    assert!(!route.queue.iter().any(|cmd|matches!(cmd,Command::ViewKey{key:Key::Tab|Key::Escape,..})));
}

#[test]
fn driver_whole_python_plan_drives_actual_decoder_and_seat_without_duplicate_downs_or_shortcut_leaks() {
    let recorder=Path::new(env!("CARGO_MANIFEST_DIR")).join("../shell-workspace/emit_switching_keys.py");
    let output=Process::new("python3").arg("-B").arg(recorder).output().unwrap();
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    let (mut driver,m,mut route)=fixture();let mut held=std::collections::BTreeSet::new();let mut new_window=None;let mut focus_count=0;let mut edit_count=0;
    let initial=route.registry.window(route.secondary);
    for line in String::from_utf8(output.stdout).unwrap().lines() {
        let fields:Vec<_>=line.split_whitespace().collect();
        match fields[0] {
            "K"=>{
                let code=match fields[1] {"alt"=>56,"alt_r"=>100,"shift"=>42,"tab"=>15,"esc"=>1,"x"=>45,other=>panic!("unexpected physical key {other}")};
                let down=fields[2]=="1";
                assert!(if down {held.insert(code)} else {held.remove(&code)},"duplicate/unmatched physical edge: {line}");
                let before=route.decoded.len();raw(&mut driver,&m,&mut route,1,code,i32::from(down));
                assert_eq!(route.decoded.len(),before+1,"actual decoder discarded a purported fresh edge: {line}");
            },
            "F"|"E"=>{
                let window=match fields[1] {"1"=>route.primary,"3"=>route.registry.window(route.secondary).unwrap(),"4"=>new_window.unwrap(),_=>unreachable!()};
                assert_eq!(route.desktop.focused(),Some(window),"{line}");assert_eq!(route.seat.active_view(),Some(Some(window)),"{line}");
                if fields[0]=="F" {focus_count+=1;} else {assert!(held.is_empty());edit_count+=1;}
            },
            "P"=>{
                for (axis,dimension,index) in [(0,1023,1),(1,767,2)] {
                    let value=fields[index].parse::<i32>().unwrap()*200/dimension-100;
                    raw(&mut driver,&m,&mut route,3,axis,value);
                }
            },
            "R"=>{
                assert!(held.is_empty());let old=route.registry.window(route.secondary).unwrap();
                let token=route.registry.begin_close(route.secondary).unwrap();route.registry.finish_close(&mut route.desktop,token,true).unwrap();
                route.seat.composition_focus(route.desktop.focused(),route.primary,&mut route.queue);
                let view=route.registry.reopen(&mut route.desktop,route.secondary).unwrap();assert_eq!(view,ViewId(4));
                new_window=route.registry.window(route.secondary);assert_ne!(new_window,Some(old));
                route.seat.focus_view(new_window,route.primary,&mut route.queue);
            },
            _=>panic!("unexpected recorder operation {line}"),
        }
    }
    assert!(held.is_empty());assert_eq!(focus_count,12);assert_eq!(edit_count,8);
    assert!(!route.queue.iter().any(|cmd|matches!(cmd,Command::ViewKey{key:Key::Tab|Key::Escape,..})),"no shortcut edge may reach any frontend");
    let mut active=initial;let mut delivered=Vec::new();
    for command in &route.queue {
        match *command {
            Command::ViewFocus{window,active:on}=>{
                if on {active=window;} else {
                    assert_eq!(active,window);assert!(!delivered.iter().any(|&(owner,_)|owner==window),"modifier remained down across blur");active=None;
                }
            },
            Command::ViewKey{window,key:key @ (Key::LeftAlt|Key::RightAlt|Key::LeftShift),state,..}=>{
                assert_eq!(window,active,"modifier edge targets inactive view");
                if state==KeyState::Pressed {assert!(!delivered.contains(&(window,key)));delivered.push((window,key));}
                else if state==KeyState::Released {let index=delivered.iter().position(|edge|*edge==(window,key)).expect("unmatched modifier release");delivered.remove(index);}
            },
            _=>{},
        }
    }
    assert!(delivered.is_empty());
    let counts=|key,state|route.queue.iter().filter(|cmd|matches!(cmd,Command::ViewKey{key:k,state:s,..} if *k==key && *s==state)).count();
    for state in [KeyState::Pressed,KeyState::Released] {
        assert_eq!(counts(Key::LeftAlt,state),8);assert_eq!(counts(Key::RightAlt,state),1);assert_eq!(counts(Key::LeftShift,state),1);
    }
    assert!(route.queue.iter().any(|cmd|matches!(cmd,Command::ViewKey{key:Key::Us('x'),state:KeyState::Pressed,modifiers:1,..})));
}
