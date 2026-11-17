//! The ordinary seat shutdown command, also usable without a display surface.
use aluminos_input::{Event,Key,KeyState};
pub fn requested(key:Key,state:KeyState,modifiers:u32)->bool{
    key==Key::Delete && state==KeyState::Pressed && modifiers&12==12
}
#[derive(Default)]
pub struct Keys{pressed:u8}
impl Keys{
    pub fn observe(&mut self,event:Event)->bool{
        match event{
            Event::Resynchronize=>{self.pressed=0;false},
            Event::Key{key,state}=>{
                let bit=match key{Key::LeftControl=>1,Key::RightControl=>2,Key::LeftAlt=>4,Key::RightAlt=>8,_=>0};
                if state==KeyState::Pressed{self.pressed|=bit;}
                if state==KeyState::Released{self.pressed&=!bit;}
                let modifiers=if self.pressed&3!=0{4}else{0}|if self.pressed&12!=0{8}else{0};
                requested(key,state,modifiers)
            },
            _=>false,
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn key(k:Key,s:KeyState)->Event{Event::Key{key:k,state:s}}
    #[test]
    fn shutdown_uses_either_control_and_alt_but_only_a_fresh_delete_press(){
        for control in [Key::LeftControl,Key::RightControl]{for alt in [Key::LeftAlt,Key::RightAlt]{
            let mut keys=Keys::default();
            assert!(!keys.observe(key(Key::Delete,KeyState::Pressed)));
            assert!(!keys.observe(key(control,KeyState::Pressed)));
            assert!(!keys.observe(key(Key::Delete,KeyState::Pressed)));
            assert!(!keys.observe(key(alt,KeyState::Pressed)));
            assert!(!keys.observe(key(Key::Delete,KeyState::Repeat)));
            assert!(!keys.observe(key(Key::Delete,KeyState::Released)));
            assert!(keys.observe(key(Key::Delete,KeyState::Pressed)));
            keys.observe(key(control,KeyState::Released));
            assert!(!keys.observe(key(Key::Delete,KeyState::Pressed)));
        }}
    }
    #[test]
    fn independent_modifier_releases_and_resync_do_not_leave_a_stuck_command(){
        let mut keys=Keys::default();
        for keycode in [Key::LeftControl,Key::RightControl,Key::LeftAlt]{keys.observe(key(keycode,KeyState::Pressed));}
        keys.observe(key(Key::LeftControl,KeyState::Released));
        assert!(keys.observe(key(Key::Delete,KeyState::Pressed)));
        keys.observe(Event::Resynchronize);
        assert!(!keys.observe(key(Key::Delete,KeyState::Pressed)));
    }
}
