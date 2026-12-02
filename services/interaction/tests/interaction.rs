use aluminos_interaction::*;

fn press(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    }
}
fn focused() -> (Interaction, SessionId) {
    let mut service = Interaction::new();
    let session = service.focus(Some(ClientId(7))).unwrap().session.unwrap();
    (service, session)
}
fn actions(result: Result<Vec<Edit>, Error>) -> Vec<Action> {
    result
        .unwrap()
        .into_iter()
        .map(|edit| edit.action)
        .collect()
}

#[test]
fn ascii_layout_modifiers_and_backspace() {
    let (mut service, session) = focused();
    assert_eq!(
        actions(service.key(session, press(Key::Us('a')))),
        [Action::InsertText("a".into())]
    );
    let mut event = press(Key::Us('1'));
    event.modifiers.shift = true;
    assert_eq!(
        actions(service.key(session, event)),
        [Action::InsertText("!".into())]
    );
    event.key = Key::Us('a');
    event.modifiers.caps_lock = true;
    assert_eq!(
        actions(service.key(session, event)),
        [Action::InsertText("a".into())]
    );
    event.modifiers.shift = false;
    assert_eq!(
        actions(service.key(session, event)),
        [Action::InsertText("A".into())]
    );
    assert_eq!(
        actions(service.key(session, press(Key::Backspace))),
        [Action::Backspace]
    );
    event.state = KeyState::Released;
    assert!(actions(service.key(session, event)).is_empty());
    assert_eq!(
        service.key(session, press(Key::Us('é'))),
        Err(Error::InvalidUsKey)
    );
}

#[test]
fn acute_preedit_commit_and_owned_results() {
    let (mut service, session) = focused();
    let preedit = service.key(session, press(Key::DeadAcute)).unwrap();
    assert_eq!(
        preedit,
        [Edit {
            session,
            action: Action::Preedit("´".into())
        }]
    );
    assert_eq!(
        actions(service.key(session, press(Key::Us('e')))),
        [Action::Commit("é".into())]
    );
    assert_eq!(preedit[0].action, Action::Preedit("´".into()));
    assert!(actions(service.cancel(session)).is_empty());
    assert_eq!(
        actions(service.key(session, press(Key::Us('x')))),
        [Action::InsertText("x".into())]
    );
}

#[test]
fn composition_cancel_backspace_and_literal_fallback() {
    let (mut service, session) = focused();
    service.key(session, press(Key::DeadAcute)).unwrap();
    assert_eq!(
        actions(service.key(session, press(Key::Backspace))),
        [Action::Cancel]
    );
    service.key(session, press(Key::DeadAcute)).unwrap();
    assert_eq!(
        actions(service.key(session, press(Key::Escape))),
        [Action::Cancel]
    );
    service.key(session, press(Key::DeadAcute)).unwrap();
    assert_eq!(
        actions(service.key(session, press(Key::Us('q')))),
        [Action::Commit("´q".into())]
    );
    service.key(session, press(Key::DeadAcute)).unwrap();
    assert_eq!(
        actions(service.commit(session)),
        [Action::Commit("´".into())]
    );
    assert!(actions(service.commit(session)).is_empty());
}

#[test]
fn focus_change_cancels_old_session_and_rejects_stale_commits() {
    let (mut service, old) = focused();
    service.key(old, press(Key::DeadAcute)).unwrap();
    let change = service.focus(Some(ClientId(7))).unwrap();
    let new = change.session.unwrap();
    assert_ne!(old, new);
    assert_eq!(
        change.cancelled,
        Some(Edit {
            session: old,
            action: Action::Cancel
        })
    );
    assert_eq!(service.commit(old), Err(Error::StaleSession));
    assert_eq!(
        service.key(old, press(Key::Us('e'))),
        Err(Error::StaleSession)
    );
    assert_eq!(
        actions(service.key(new, press(Key::Us('e')))),
        [Action::InsertText("e".into())]
    );
    assert!(service.is_current(new));
    service.focus(None).unwrap();
    assert!(!service.is_current(new));
    assert_eq!(service.cancel(new), Err(Error::StaleSession));
}

#[test]
fn clipboard_unset_empty_owned_and_unicode() {
    let mut clipboard = Clipboard::new();
    assert_eq!(clipboard.paste(), None);
    clipboard.set(String::new());
    assert_eq!(clipboard.paste(), Some(String::new()));
    clipboard.set("café 🦀".into());
    let mut snapshot = clipboard.paste().unwrap();
    snapshot.push('!');
    assert_eq!(clipboard.paste().as_deref(), Some("café 🦀"));
    clipboard.set("replacement".into());
    assert_eq!(snapshot, "café 🦀!");
    clipboard.clear();
    assert_eq!(clipboard.paste(), None);
}

#[test]
fn commands_use_selection_and_request_edits_without_mutating_editor() {
    let (mut service, session) = focused();
    assert_eq!(
        service.command(session, ClipboardCommand::Paste),
        Err(Error::ClipboardUnset)
    );
    let document = String::from("hello world");
    assert!(
        actions(service.command(
            session,
            ClipboardCommand::Copy {
                selection: document[0..5].into()
            }
        ))
        .is_empty()
    );
    assert_eq!(
        actions(service.command(session, ClipboardCommand::Paste)),
        [Action::InsertText("hello".into())]
    );
    assert_eq!(
        actions(service.command(
            session,
            ClipboardCommand::Cut {
                selection: document[6..].into()
            }
        )),
        [Action::DeleteSelection]
    );
    assert_eq!(document, "hello world");
    assert_eq!(
        actions(service.command(session, ClipboardCommand::Paste)),
        [Action::InsertText("world".into())]
    );
    service
        .command(
            session,
            ClipboardCommand::Copy {
                selection: String::new(),
            },
        )
        .unwrap();
    assert_eq!(
        actions(service.command(session, ClipboardCommand::Paste)),
        [Action::InsertText(String::new())]
    );
}

#[test]
fn stale_commands_cannot_replace_clipboard_and_paste_cancels_preedit() {
    let (mut service, old) = focused();
    service
        .command(
            old,
            ClipboardCommand::Copy {
                selection: "keep".into(),
            },
        )
        .unwrap();
    let new = service.focus(Some(ClientId(8))).unwrap().session.unwrap();
    assert_eq!(
        service.command(
            old,
            ClipboardCommand::Cut {
                selection: "stale".into()
            }
        ),
        Err(Error::StaleSession)
    );
    assert_eq!(
        service.command(old, ClipboardCommand::Paste),
        Err(Error::StaleSession)
    );
    service.key(new, press(Key::DeadAcute)).unwrap();
    assert_eq!(
        actions(service.command(new, ClipboardCommand::Paste)),
        [Action::Cancel, Action::InsertText("keep".into())]
    );
    assert_eq!(
        actions(service.key(new, press(Key::Us('e')))),
        [Action::InsertText("e".into())]
    );
}

#[test]
fn shortcuts_are_requests_and_dead_key_state_is_bounded() {
    let (mut service, session) = focused();
    let mut event = press(Key::Us('c'));
    event.modifiers.control = true;
    assert_eq!(
        actions(service.key(session, event)),
        [Action::ClipboardRequest(ClipboardRequest::Copy)]
    );
    event.key = Key::Us('x');
    assert_eq!(
        actions(service.key(session, event)),
        [Action::ClipboardRequest(ClipboardRequest::Cut)]
    );
    event.key = Key::Us('v');
    assert_eq!(
        actions(service.key(session, event)),
        [Action::ClipboardRequest(ClipboardRequest::Paste)]
    );
    event.key = Key::Us('\'');
    event.modifiers = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    assert_eq!(
        actions(service.key(session, event)),
        [Action::Preedit("´".into())]
    );
    for _ in 0..100 {
        assert_eq!(
            actions(service.key(session, press(Key::DeadAcute))),
            [Action::Commit("´".into()), Action::Preedit("´".into())]
        );
    }
    assert_eq!(
        actions(service.key(session, press(Key::Us('e')))),
        [Action::Commit("é".into())]
    );
}

#[test]
fn pinyin_preedit_is_owned_and_commit_uses_system_dictionary() {
    let (mut service, session) = focused();
    assert_eq!(service.input_method(), InputMethod::Latin);
    assert!(
        service
            .set_input_method(session, InputMethod::PinyinTest)
            .unwrap()
            .is_empty()
    );
    let mut retained = Vec::new();
    for (i, c) in "nihao".chars().enumerate() {
        let edits = service.key(session, press(Key::Us(c))).unwrap();
        assert_eq!(edits[0].action, Action::Preedit("nihao"[..=i].into()));
        retained.push(edits);
    }
    assert_eq!(
        actions(service.key(session, press(Key::Us(' ')))),
        [Action::Commit("你好".into())]
    );
    assert_eq!(retained[0][0].action, Action::Preedit("n".into()));
    assert!(service.commit(session).unwrap().is_empty());
    for c in "zhongguo".chars() {
        service.key(session, press(Key::Us(c))).unwrap();
    }
    assert_eq!(
        actions(service.key(session, press(Key::Enter))),
        [Action::Commit("中国".into())]
    );
}

#[test]
fn pinyin_editing_fallback_keeps_preedit_until_explicit_commit() {
    let (mut service, session) = focused();
    service
        .set_input_method(session, InputMethod::PinyinTest)
        .unwrap();
    for c in "nix".chars() {
        service.key(session, press(Key::Us(c))).unwrap();
    }
    assert_eq!(
        actions(service.key(session, press(Key::Backspace))),
        [Action::Preedit("ni".into())]
    );
    assert_eq!(
        actions(service.key(session, press(Key::Us(',')))),
        [Action::Commit("你".into()), Action::InsertText(",".into())]
    );
    for c in "unknown".chars() {
        service.key(session, press(Key::Us(c))).unwrap();
    }
    assert_eq!(
        actions(service.commit(session)),
        [Action::Commit("unknown".into())]
    );
    for n in 1..=257 {
        assert_eq!(
            actions(service.key(session, press(Key::Us('x')))),
            [Action::Preedit("x".repeat(n))]
        );
    }
    assert_eq!(
        actions(service.key(session, press(Key::Us('y')))),
        [Action::Preedit(format!("{}y","x".repeat(257)))]
    );
    assert_eq!(
        actions(service.key(session, press(Key::Backspace))),
        [Action::Preedit("x".repeat(257))]
    );
    assert_eq!(actions(service.key(session,press(Key::Escape))),[Action::Cancel]);
    assert_eq!(
        actions(service.key(session, press(Key::Backspace))),
        [Action::Backspace]
    );
    let mut shifted = press(Key::Us('a'));
    shifted.modifiers.shift = true;
    assert_eq!(
        actions(service.key(session, shifted)),
        [Action::InsertText("A".into())]
    );
}

#[test]
fn pinyin_method_and_focus_changes_cannot_commit_or_leak_old_composition() {
    let (mut service, old) = focused();
    service.key(old, press(Key::DeadAcute)).unwrap();
    assert_eq!(
        actions(service.set_input_method(old, InputMethod::PinyinTest)),
        [Action::Cancel]
    );
    service.key(old, press(Key::Us('n'))).unwrap();
    assert!(
        service
            .set_input_method(old, InputMethod::PinyinTest)
            .unwrap()
            .is_empty()
    );
    let next = service.focus(Some(ClientId(9))).unwrap();
    assert_eq!(
        next.cancelled.unwrap(),
        Edit {
            session: old,
            action: Action::Cancel
        }
    );
    let session = next.session.unwrap();
    assert_eq!(
        service.set_input_method(old, InputMethod::Latin),
        Err(Error::StaleSession)
    );
    assert_eq!(service.input_method(), InputMethod::PinyinTest);
    service.key(session, press(Key::Us('n'))).unwrap();
    let mut released = press(Key::Us('i'));
    released.state = KeyState::Released;
    assert!(service.key(session, released).unwrap().is_empty());
    assert_eq!(
        service.key(session, press(Key::Us('é'))),
        Err(Error::InvalidUsKey)
    );
    assert_eq!(
        actions(service.commit(session)),
        [Action::Commit("n".into())]
    );
    service.key(session, press(Key::Us('h'))).unwrap();
    assert_eq!(
        actions(service.set_input_method(session, InputMethod::Latin)),
        [Action::Cancel]
    );
    assert_eq!(
        actions(service.key(session, press(Key::Us('i')))),
        [Action::InsertText("i".into())]
    );
}

#[test]
fn pinyin_clipboard_and_cancel_follow_existing_focus_contract() {
    let (mut service, session) = focused();
    service
        .set_input_method(session, InputMethod::PinyinTest)
        .unwrap();
    service.key(session, press(Key::Us('n'))).unwrap();
    assert_eq!(
        service.command(session, ClipboardCommand::Paste),
        Err(Error::ClipboardUnset)
    );
    service
        .command(
            session,
            ClipboardCommand::Copy {
                selection: "你好".into(),
            },
        )
        .unwrap();
    service.key(session, press(Key::Us('i'))).unwrap();
    assert_eq!(
        actions(service.command(session, ClipboardCommand::Paste)),
        [Action::Cancel, Action::InsertText("你好".into())]
    );
    service.key(session, press(Key::Us('h'))).unwrap();
    assert_eq!(
        actions(service.key(session, press(Key::Escape))),
        [Action::Cancel]
    );
    assert!(service.cancel(session).unwrap().is_empty());
}

#[test]
fn password_clipboard_preserves_intervening_copies_even_with_identical_text() {
    let mut clipboard = Clipboard::new();
    let pending = clipboard.generation();
    clipboard.set("user copy".into());
    assert_eq!(clipboard.set_if_current(pending, "password".into()), None);
    assert_eq!(clipboard.paste().as_deref(), Some("user copy"));

    let secret = clipboard.set_if_current(clipboard.generation(), "same".into()).unwrap();
    clipboard.set("same".into());
    clipboard.clear_if_current(secret);
    assert_eq!(clipboard.paste().as_deref(), Some("same"));

    let current = clipboard.set_if_current(clipboard.generation(), "password".into()).unwrap();
    clipboard.clear_if_current(current);
    assert_eq!(clipboard.paste(), None);
}

#[test]
fn clipboard_history_restores_full_text_and_excludes_expiring_secrets() {
    let mut clipboard = Clipboard::new();
    let text = "🙂".repeat(120);
    clipboard.set(text.clone());
    let (id, preview) = clipboard.history_preview(0).unwrap();
    assert_eq!(preview, "🙂".repeat(100));
    clipboard.set("next\nline".into());
    assert_eq!(clipboard.history_preview(0).unwrap().1, "next line");
    let secret = clipboard.set_if_current(clipboard.generation(), "temporary".into()).unwrap();
    clipboard.clear_if_current(secret);
    assert_eq!(clipboard.history_preview(1).unwrap().0, id);
    assert!(clipboard.history_preview(2).is_none());
    assert!(clipboard.restore_history(id));
    assert_eq!(clipboard.paste(), Some(text));
    assert!(clipboard.history_preview(2).is_none());
}

#[test]
fn shell_method_selection_preserves_pending_composition_until_focus_changes() {
    let (mut service, session) = focused();
    assert!(service.select_idle_input_method(InputMethod::PinyinTest));
    service.key(session, press(Key::Us('n'))).unwrap();
    assert!(!service.select_idle_input_method(InputMethod::Latin));
    assert_eq!(service.input_method(), InputMethod::PinyinTest);
    let change = service.focus(None).unwrap();
    assert_eq!(change.cancelled.unwrap().action, Action::Cancel);
    assert!(service.select_idle_input_method(InputMethod::Latin));
    assert_eq!(service.input_method(), InputMethod::Latin);
}

#[test]
fn notification_history_tracks_transitions_and_uses_stable_dismiss_ids() {
    let mut system = Interaction::new();
    let notices = system.notifications();
    notices.observe_network(false, 0);
    notices.observe_network(false, 0);
    assert_eq!(notices.entries().count(), 0);
    notices.observe_network(true, 0);
    let first = notices.entries().next().unwrap();
    assert_eq!(first.1, SystemNotice::NetworkConnected);
    assert_eq!(notices.toast(), Some(first.0));
    notices.observe_network(true, 4500);
    assert_eq!(notices.toast(), None);
    notices.toggle_quiet();
    notices.observe_network(false, 0);
    assert!(notices.quiet());
    assert_eq!(notices.entries().next().unwrap().1, SystemNotice::NetworkDisconnected);
    assert!(notices.dismiss(first.0));
    assert!(!notices.dismiss(first.0));
    for n in 0..100 { notices.observe_network(n % 2 == 0, n); }
    assert_eq!(notices.entries().count(), 64);
    notices.clear();
    assert_eq!(notices.entries().count(), 0);
}

#[test]
fn pinyin_commits_longest_phrases_and_syllables_atomically() {
    let (mut service, session) = focused();
    service.set_input_method(session, InputMethod::PinyinTest).unwrap();
    for (spelling, expected) in [
        ("yinyue", "音乐"),
        ("liulanqi", "浏览器"),
        ("woxuexizhongwen", "我学习中文"),
        ("shanming", "山名"),
        ("xian", "先"),
        ("nihaox", "nihaox"),
    ] {
        for c in spelling.chars() {
            service.key(session, press(Key::Us(c))).unwrap();
        }
        assert_eq!(actions(service.commit(session)), [Action::Commit(expected.into())]);
    }
}

#[test]
fn pinyin_discards_pending_multi_syllable_words_on_cancel_and_refocus() {
    let (mut service, old) = focused();
    service.set_input_method(old, InputMethod::PinyinTest).unwrap();
    for c in "beijing".chars() {
        service.key(old, press(Key::Us(c))).unwrap();
    }
    assert_eq!(actions(service.cancel(old)), [Action::Cancel]);
    assert!(service.commit(old).unwrap().is_empty());
    for c in "diannao".chars() {
        service.key(old, press(Key::Us(c))).unwrap();
    }
    let change = service.focus(Some(ClientId(42))).unwrap();
    assert_eq!(change.cancelled, Some(Edit { session: old, action: Action::Cancel }));
    assert_eq!(service.commit(old), Err(Error::StaleSession));
    assert!(service.commit(change.session.unwrap()).unwrap().is_empty());
}
