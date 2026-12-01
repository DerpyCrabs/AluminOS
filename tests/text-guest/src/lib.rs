#![cfg(test)]
extern crate alloc;
#[path="../../../kernel/src/text_guest.rs"]
mod guest;
#[test]
fn actual_composition_copy_focus_paste_and_raster() {
    use aluminos_input::{InputSink,Event,Key,KeyState,Axis,Button};
    fn key(s:&mut guest::State,k:Key,pressed:bool){s.batch(&[Event::Key{key:k,state:if pressed{KeyState::Pressed}else{KeyState::Released}}]);}
    fn press(s:&mut guest::State,k:Key){key(s,k,true);key(s,k,false);}
    fn click(s:&mut guest::State,x:u32,y:u32){s.batch(&[
        Event::Absolute{axis:Axis::X,position:((x*65535+511)/1023)as u16},
        Event::Absolute{axis:Axis::Y,position:((y*65535+383)/767)as u16},
        Event::Button{button:Button::Primary,pressed:true},
        Event::Button{button:Button::Primary,pressed:false}]);}
    let mut s=guest::State::new().unwrap();
    assert!(!s.complete());
    s.render().unwrap();
    click(&mut s,160,180);
    for c in "caf".chars(){press(&mut s,Key::Us(c));}
    key(&mut s,Key::LeftAlt,true);press(&mut s,Key::Us('\''));key(&mut s,Key::LeftAlt,false);
    assert!(s.preedit_ready());assert_eq!(s.source(),"caf");
    s.render().unwrap();
    press(&mut s,Key::Us('e'));assert_eq!(s.source(),"café");
    press(&mut s,Key::Us(' '));
    key(&mut s,Key::LeftControl,true);press(&mut s,Key::Us(' '));key(&mut s,Key::LeftControl,false);
    for c in "nihao".chars(){press(&mut s,Key::Us(c));}
    assert!(s.pinyin_ready());assert_eq!(s.source(),"café ");s.render().unwrap();
    press(&mut s,Key::Us(' '));assert_eq!(s.source(),"café 你好");
    key(&mut s,Key::LeftControl,true);press(&mut s,Key::Us('a'));press(&mut s,Key::Us('c'));key(&mut s,Key::LeftControl,false);
    click(&mut s,700,310);
    assert!(!s.complete());assert_eq!(s.destination(),"");
    key(&mut s,Key::LeftControl,true);press(&mut s,Key::Us('v'));key(&mut s,Key::LeftControl,false);
    assert!(s.complete());assert_eq!(s.destination(),"café 你好");
    let f=s.render().unwrap();
    let black=(276..310).flat_map(|y|(448..628).map(move |x|(x,y))).filter(|&(x,y)| f.bytes()[y*f.stride()+x*4..y*f.stride()+x*4+3]==[0,0,0]).count();
    assert!(black>=30,"visible black destination caret required");
    for (x,y,w) in [(96usize,148usize,100usize),(448,276,100)] {
        assert!((y..y+32).any(|py|(x..x+w).any(|px|f.bytes()[py*f.stride()+px*4]<100)),"actual glyph ink required");
    }
}
