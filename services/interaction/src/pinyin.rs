use crate::{
    Edit, Error, InputMethod, Interaction, Key, KeyEvent, KeyState, SessionId, abi, checked,
};
use alloc::vec::Vec;

impl Interaction {
    pub fn input_method(&self) -> InputMethod {
        match checked(abi::ime_status(self.id()))
            .expect("session status")
            .kind
        {
            0 => InputMethod::Latin,
            1 => InputMethod::PinyinTest,
            _ => unreachable!("invalid input method"),
        }
    }

    /// Changing the method while idle must preserve any outstanding preedit.
    pub fn select_idle_input_method(&mut self, method: InputMethod) -> bool {
        checked(abi::ime_idle_method(self.id(), method as u32))
            .expect("idle method")
            .value
            != 0
    }

    /// Apply the returned cancellation before another event.
    pub fn set_input_method(
        &mut self,
        session: SessionId,
        method: InputMethod,
    ) -> Result<Vec<Edit>, Error> {
        self.dispatch(session, 1, method as u32, 0, 0, "")
    }

    pub fn cancel(&mut self, session: SessionId) -> Result<Vec<Edit>, Error> {
        self.dispatch(session, 2, 0, 0, 0, "")
    }

    /// Accept the pending accent or spelling.
    pub fn commit(&mut self, session: SessionId) -> Result<Vec<Edit>, Error> {
        self.dispatch(session, 3, 0, 0, 0, "")
    }

    pub fn key(&mut self, session: SessionId, event: KeyEvent) -> Result<Vec<Edit>, Error> {
        let code = match event.key {
            Key::Us(c) => c as u32,
            Key::DeadAcute => 0x110000,
            Key::Backspace => 0x110001,
            Key::Escape => 0x110002,
            Key::Enter => 0x110003,
            Key::Tab => 0x110004,
            Key::Other => 0x110005,
        };
        let m = event.modifiers;
        let mods = m.shift as u32
            | (m.control as u32) << 1
            | (m.alt as u32) << 2
            | (m.meta as u32) << 3
            | (m.caps_lock as u32) << 4;
        self.dispatch(
            session,
            0,
            code,
            (event.state == KeyState::Released) as u32,
            mods,
            "",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, ClientId, Modifiers};

    #[test]
    fn dictionary_is_strictly_sorted() {
        let mut system = Interaction::new();
        let session = system.focus(Some(ClientId(0))).unwrap().session.unwrap();
        system
            .set_input_method(session, InputMethod::PinyinTest)
            .unwrap();
        let mut previous = "";
        for line in include_str!("../derpl/interaction_ime/pinyin.derp").lines() {
            let Some((_, entry)) = line.split_once("=> Entry { key: \"") else {
                continue;
            };
            let (key, text) = entry.split_once("\", text: \"").unwrap();
            if key.is_empty() {
                continue;
            }
            assert!(key > previous);
            previous = key;
            for c in key.chars() {
                system
                    .key(
                        session,
                        KeyEvent {
                            key: Key::Us(c),
                            state: KeyState::Pressed,
                            modifiers: Modifiers::default(),
                        },
                    )
                    .unwrap();
            }
            let expected = text.split_once('"').unwrap().0;
            assert_eq!(
                system.commit(session).unwrap(),
                [Edit {
                    session,
                    action: Action::Commit(expected.into())
                }]
            );
        }
        assert_eq!(previous, "zuo");
    }
}
