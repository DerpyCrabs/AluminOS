use aluminos_derp::connection::*;
#[test]
fn supported_origins_are_canonical_and_never_silently_upgrade_transport() {
    assert_eq!(Origin::parse("HTTPS://Media.Example:0443/").unwrap().as_str(),"https://media.example");
    assert_eq!(Origin::parse("https://media.example:8443").unwrap().as_str(),"https://media.example:8443");
    for value in ["http://media.example", "https://127.0.0.1", "https://[::1]", "https://user:pass@host", "https://host/path", "https://host?x", "https://host#x", "https://host:0", "https://host\\evil", "https://host\n", "https://0x7f.1", "https://host."] {
        assert!(Origin::parse(value).is_err(),"{value:?}");
    }
}
#[test]
fn switch_keeps_old_generation_until_native_drain_and_veto_preserves_session() {
    let mut c=Connection::external(Origin::parse("https://old.example").unwrap());
    let generation=c.generation();assert!(c.connected(generation));
    let ticket=c.begin(Some(ServerChoice::External(Origin::parse("https://new.example").unwrap()))).unwrap();
    assert_eq!(c.generation(),generation);assert_eq!(c.state(),ConnectionState::Connected);
    assert!(c.switching());assert!(!c.can_launch());assert_eq!(c.commit(ticket,false),Err(Failure::NotDrained));
    assert_eq!(c.begin(None),Err(Failure::Busy));assert!(c.cancel(ticket,Failure::CloseVeto));
    assert_eq!(c.generation(),generation);assert_eq!(c.state(),ConnectionState::Connected);assert!(c.can_launch());
    let fresh=c.begin(Some(ServerChoice::External(Origin::parse("https://new.example").unwrap()))).unwrap();
    assert_eq!(c.commit(ticket,true),Err(Failure::Stale));c.commit(fresh,true).unwrap();
    assert_ne!(c.generation(),generation);assert_eq!(c.state(),ConnectionState::Connecting);
    assert!(!c.connected(generation));assert!(!c.failed(generation,Failure::Transport));
    assert!(c.connected(c.generation()));
}
#[test]
fn disconnect_retry_and_unavailable_native_choice_report_truthfully() {
    let mut c=Connection::external(Origin::parse("https://media.example").unwrap());let g=c.generation();c.connected(g);
    assert_eq!(c.begin(Some(ServerChoice::InOs)),Err(Failure::InOsUnavailable));assert_eq!(c.generation(),g);assert!(c.can_launch());
    let ticket=c.begin(None).unwrap();c.commit(ticket,true).unwrap();assert_eq!(c.state(),ConnectionState::Disconnected);assert!(!c.can_launch());
    let ticket=c.begin(c.selected().cloned()).unwrap();c.commit(ticket,true).unwrap();assert_eq!(c.state(),ConnectionState::Connecting);
    assert!(!c.connected(g));let g=c.generation();assert!(c.failed(g,Failure::Transport));assert_eq!(c.state(),ConnectionState::Failed);
    assert_eq!(c.error(),Some(Failure::Transport));assert!(!c.can_launch());
}
#[test]
fn status_revision_notifies_real_changes_without_repeated_connected_redraws() {
    let mut c=Connection::external(Origin::parse("https://media.example").unwrap());
    let generation=c.generation();let first=c.revision();c.connected(generation);assert!(c.revision()>first);
    let ready=c.revision();c.connected(generation);assert_eq!(c.revision(),ready);
    c.disconnected(generation);assert!(c.revision()>ready);let lost=c.revision();c.disconnected(generation);assert_eq!(c.revision(),lost);
    c.begin(Some(ServerChoice::InOs)).unwrap_err();assert!(c.revision()>lost);let unavailable=c.revision();c.begin(Some(ServerChoice::InOs)).unwrap_err();assert_eq!(c.revision(),unavailable);
    let ticket=c.begin(None).unwrap();assert!(c.revision()>unavailable);let closing=c.revision();assert!(!c.connected(ConnectionGeneration(999)));assert_eq!(c.revision(),closing);
    c.cancel(ticket,Failure::CloseVeto);assert!(c.revision()>closing);
}
#[test]
fn installed_native_capability_admits_selection_but_does_not_claim_connected(){
    let mut c=Connection::external(Origin::parse("https://media.example").unwrap());
    assert!(!c.snapshot().unwrap().in_os_available);assert_eq!(c.begin(Some(ServerChoice::InOs)),Err(Failure::InOsUnavailable));
    let before=c.revision();c.native_installed();assert!(c.snapshot().unwrap().in_os_available);assert_eq!(c.error(),None);assert!(c.revision()>before);let installed=c.revision();c.native_installed();assert_eq!(c.revision(),installed);
    let old=c.generation();let ticket=c.begin(Some(ServerChoice::InOs)).unwrap();assert_eq!(c.commit(ticket,false),Err(Failure::NotDrained));assert_eq!(c.generation(),old);c.commit(ticket,true).unwrap();assert_eq!(c.state(),ConnectionState::Connecting);assert_eq!(c.selected(),Some(&ServerChoice::InOs));assert!(!c.connected(old));
}
