use aluminos_input::{Event, Key, KeyState};
use aluminos_interaction::{ClientId, Interaction};
use aluminos_text::{Editor, Error, TextInput};

fn key(
    input: &mut TextInput,
    system: &mut Interaction,
    editor: &mut Editor,
    key: Key,
    state: KeyState,
) {
    input
        .handle(system, Some(editor), Event::Key { key, state })
        .unwrap();
}
fn press(input: &mut TextInput, system: &mut Interaction, editor: &mut Editor, k: Key) {
    key(input, system, editor, k, KeyState::Pressed);
    key(input, system, editor, k, KeyState::Released);
}
fn chord(
    input: &mut TextInput,
    system: &mut Interaction,
    editor: &mut Editor,
    modifier: Key,
    k: Key,
) {
    key(input, system, editor, modifier, KeyState::Pressed);
    press(input, system, editor, k);
    key(input, system, editor, modifier, KeyState::Released);
}
#[test]
fn two_editors_share_real_composition_and_clipboard() {
    let (mut system, mut input) = (Interaction::new(), TextInput::new());
    let (mut a, mut b) = (
        Editor::new(ClientId(1), String::new()),
        Editor::new(ClientId(2), String::new()),
    );
    input.focus(&mut system, None, Some(&mut a)).unwrap();
    chord(&mut input, &mut system, &mut a, Key::LeftAlt, Key::Us('\''));
    assert_eq!(a.display().preedit.unwrap().text, "´");
    assert_eq!(a.display().text, "");
    press(&mut input, &mut system, &mut a, Key::Us('e'));
    assert_eq!(a.display().text, "é");
    chord(
        &mut input,
        &mut system,
        &mut a,
        Key::LeftControl,
        Key::Us('a'),
    );
    chord(
        &mut input,
        &mut system,
        &mut a,
        Key::LeftControl,
        Key::Us('c'),
    );
    input
        .focus(&mut system, Some(&mut a), Some(&mut b))
        .unwrap();
    chord(
        &mut input,
        &mut system,
        &mut b,
        Key::LeftControl,
        Key::Us('v'),
    );
    assert_eq!(b.display().text, "é");
    chord(
        &mut input,
        &mut system,
        &mut b,
        Key::LeftControl,
        Key::Us('a'),
    );
    chord(
        &mut input,
        &mut system,
        &mut b,
        Key::LeftControl,
        Key::Us('x'),
    );
    assert_eq!(b.display().text, "");
    input
        .focus(&mut system, Some(&mut b), Some(&mut a))
        .unwrap();
    a.select(&mut system, 2, 2).unwrap();
    chord(
        &mut input,
        &mut system,
        &mut a,
        Key::LeftControl,
        Key::Us('v'),
    );
    assert_eq!(a.display().text, "éé");
}
#[test]
fn focus_and_caret_cancel_and_stale_editor_cannot_mutate() {
    let (mut system, mut input) = (Interaction::new(), TextInput::new());
    let (mut a, mut b) = (
        Editor::new(ClientId(1), "éx".into()),
        Editor::new(ClientId(2), String::new()),
    );
    input.focus(&mut system, None, Some(&mut a)).unwrap();
    chord(&mut input, &mut system, &mut a, Key::LeftAlt, Key::Us('\''));
    assert_eq!(a.select(&mut system, 1, 1), Err(Error::InvalidBoundary));
    assert!(a.display().preedit.is_some());
    press(&mut input, &mut system, &mut a, Key::Left);
    assert!(a.display().preedit.is_none());
    press(&mut input, &mut system, &mut a, Key::Us('e'));
    assert_eq!(a.display().text, "éex");
    chord(&mut input, &mut system, &mut a, Key::LeftAlt, Key::Us('\''));
    input
        .focus(&mut system, Some(&mut a), Some(&mut b))
        .unwrap();
    assert!(a.display().preedit.is_none());
    assert_eq!(a.select(&mut system, 0, 0), Err(Error::StaleSession));
    chord(&mut input, &mut system, &mut b, Key::LeftAlt, Key::Us('\''));
    system.focus(None).unwrap();
    assert_eq!(
        input.handle(
            &mut system,
            Some(&mut b),
            Event::Key {
                key: Key::Us('e'),
                state: KeyState::Pressed
            }
        ),
        Err(Error::StaleSession)
    );
    assert!(b.display().preedit.is_none());
    assert_eq!(b.display().text, "");
}
#[test]
fn unicode_scalar_selection_repeat_modifiers_and_loss() {
    let (mut system, mut input) = (Interaction::new(), TextInput::new());
    let mut e = Editor::new(ClientId(7), "aé🙂".into());
    input.focus(&mut system, None, Some(&mut e)).unwrap();
    press(&mut input, &mut system, &mut e, Key::Backspace);
    assert_eq!(e.display().text, "aé");
    key(
        &mut input,
        &mut system,
        &mut e,
        Key::LeftShift,
        KeyState::Pressed,
    );
    key(
        &mut input,
        &mut system,
        &mut e,
        Key::RightShift,
        KeyState::Pressed,
    );
    key(
        &mut input,
        &mut system,
        &mut e,
        Key::LeftShift,
        KeyState::Released,
    );
    press(&mut input, &mut system, &mut e, Key::Left);
    assert_eq!(e.display().selection, 1..3);
    press(&mut input, &mut system, &mut e, Key::Us('b'));
    assert_eq!(e.display().text, "aB");
    input
        .handle(&mut system, Some(&mut e), Event::Resynchronize)
        .unwrap();
    key(
        &mut input,
        &mut system,
        &mut e,
        Key::Us('c'),
        KeyState::Repeat,
    );
    press(&mut input, &mut system, &mut e, Key::CapsLock);
    key(
        &mut input,
        &mut system,
        &mut e,
        Key::CapsLock,
        KeyState::Repeat,
    );
    press(&mut input, &mut system, &mut e, Key::Us('d'));
    assert_eq!(e.display().text, "aBcD");
}
#[test]
fn composition_replaces_selection_and_unset_paste_preserves_it() {
    let (mut system, mut input) = (Interaction::new(), TextInput::new());
    let mut e = Editor::new(ClientId(1), "hello".into());
    input.focus(&mut system, None, Some(&mut e)).unwrap();
    e.select(&mut system, 0, 5).unwrap();
    chord(&mut input, &mut system, &mut e, Key::LeftAlt, Key::Us('\''));
    key(
        &mut input,
        &mut system,
        &mut e,
        Key::LeftControl,
        KeyState::Pressed,
    );
    assert_eq!(
        input.handle(
            &mut system,
            Some(&mut e),
            Event::Key {
                key: Key::Us('v'),
                state: KeyState::Pressed
            }
        ),
        Err(Error::Interaction(
            aluminos_interaction::Error::ClipboardUnset
        ))
    );
    key(
        &mut input,
        &mut system,
        &mut e,
        Key::LeftControl,
        KeyState::Released,
    );
    assert_eq!(e.display().preedit.unwrap().replacement, 0..5);
    press(&mut input, &mut system, &mut e, Key::Us('e'));
    assert_eq!(e.display().text, "é");
    assert_eq!(e.display().caret, 2);
}
#[test]
fn seat_modifiers_survive_focus_and_loss_cancels_composition() {
    let (mut system, mut input) = (Interaction::new(), TextInput::new());
    let (mut a, mut b) = (
        Editor::new(ClientId(1), String::new()),
        Editor::new(ClientId(2), String::new()),
    );
    input.focus(&mut system, None, Some(&mut a)).unwrap();
    key(
        &mut input,
        &mut system,
        &mut a,
        Key::LeftShift,
        KeyState::Pressed,
    );
    input
        .focus(&mut system, Some(&mut a), Some(&mut b))
        .unwrap();
    press(&mut input, &mut system, &mut b, Key::Us('a'));
    assert_eq!(b.display().text, "A");
    key(
        &mut input,
        &mut system,
        &mut b,
        Key::LeftShift,
        KeyState::Released,
    );
    chord(&mut input, &mut system, &mut b, Key::LeftAlt, Key::Us('\''));
    input
        .handle(&mut system, Some(&mut b), Event::Resynchronize)
        .unwrap();
    assert!(b.display().preedit.is_none());
    press(&mut input, &mut system, &mut b, Key::Us('e'));
    assert_eq!(b.display().text, "Ae");
    b.select(&mut system, 0, 0).unwrap();
    press(&mut input, &mut system, &mut b, Key::Delete);
    assert_eq!(b.display().text, "e");
    chord(&mut input, &mut system, &mut b, Key::LeftAlt, Key::Us('\''));
    press(&mut input, &mut system, &mut b, Key::Tab);
    assert_eq!(b.display().text, "´e");
    assert!(b.display().preedit.is_none());
}

#[test]
fn system_pinyin_composes_at_selection_and_copies_between_editors() {
    use aluminos_interaction::InputMethod;
    let (mut system, mut input) = (Interaction::new(), TextInput::new());
    let (mut a, mut b) = (
        Editor::new(ClientId(1), "old".into()),
        Editor::new(ClientId(2), String::new()),
    );
    input.focus(&mut system, None, Some(&mut a)).unwrap();
    a.select(&mut system, 0, 3).unwrap();
    a.set_input_method(&mut system, InputMethod::PinyinTest)
        .unwrap();
    for c in "nihao".chars() {
        press(&mut input, &mut system, &mut a, Key::Us(c));
    }
    assert_eq!(a.display().text, "old");
    assert_eq!(a.display().preedit.unwrap().text, "nihao");
    press(&mut input, &mut system, &mut a, Key::Us(' '));
    assert_eq!(a.display().text, "你好");
    assert!(a.display().preedit.is_none());
    chord(
        &mut input,
        &mut system,
        &mut a,
        Key::LeftControl,
        Key::Us('a'),
    );
    chord(
        &mut input,
        &mut system,
        &mut a,
        Key::LeftControl,
        Key::Us('c'),
    );
    input
        .focus(&mut system, Some(&mut a), Some(&mut b))
        .unwrap();
    chord(
        &mut input,
        &mut system,
        &mut b,
        Key::LeftControl,
        Key::Us('v'),
    );
    assert_eq!(b.display().text, "你好");
    press(&mut input, &mut system, &mut b, Key::Us('n'));
    b.set_input_method(&mut system, InputMethod::Latin).unwrap();
    assert!(b.display().preedit.is_none());
    assert_eq!(b.display().text, "你好");
}

#[test]
fn physical_mode_shortcut_toggles_once_and_cancels_preedit() {
    use aluminos_interaction::InputMethod;
    let (mut system,mut input)=(Interaction::new(),TextInput::new());
    let mut editor=Editor::new(ClientId(1),String::new());
    input.focus(&mut system,None,Some(&mut editor)).unwrap();
    key(&mut input,&mut system,&mut editor,Key::LeftControl,KeyState::Pressed);
    key(&mut input,&mut system,&mut editor,Key::Us(' '),KeyState::Pressed);
    assert_eq!(system.input_method(),InputMethod::PinyinTest);
    key(&mut input,&mut system,&mut editor,Key::Us(' '),KeyState::Pressed);
    key(&mut input,&mut system,&mut editor,Key::Us(' '),KeyState::Repeat);
    assert_eq!(system.input_method(),InputMethod::PinyinTest);
    key(&mut input,&mut system,&mut editor,Key::Us(' '),KeyState::Released);
    key(&mut input,&mut system,&mut editor,Key::LeftControl,KeyState::Released);
    press(&mut input,&mut system,&mut editor,Key::Us('n'));
    assert_eq!(editor.display().preedit.unwrap().text,"n");
    chord(&mut input,&mut system,&mut editor,Key::LeftControl,Key::Us(' '));
    assert_eq!(system.input_method(),InputMethod::Latin);
    assert!(editor.display().preedit.is_none());
    assert_eq!(editor.display().text,"");
}
