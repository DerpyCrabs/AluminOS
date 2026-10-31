use aluminos_derp::{preferences::*,Error};
#[test]
fn typed_updates_are_prepared_atomically_and_stale_drafts_cannot_overwrite(){
    let mut value=Preferences::new();assert!(value.modes().is_empty());let first=value.prepare(Operation::ViewMode("",ViewMode::List)).unwrap();assert!(value.modes().is_empty());assert_eq!(value.revision(),1);let stale=value.prepare(Operation::ViewMode("",ViewMode::Grid)).unwrap();value.commit(first).unwrap();assert_eq!(value.modes(),&[(String::new(),ViewMode::List)]);let revision=value.revision();assert_eq!(value.commit(stale),Err(Error::State));assert_eq!(value.revision(),revision);assert_eq!(value.modes()[0].1,ViewMode::List);
    let saved=value.prepare(Operation::AutoSave("notes.txt",AutoSave{enabled:true,read_only:Some(false)})).unwrap();value.commit(saved).unwrap();assert_eq!(value.auto_save()[0].1.read_only,Some(false));let saved=value.prepare(Operation::AutoSave("notes.txt",AutoSave{enabled:false,read_only:None})).unwrap();value.commit(saved).unwrap();assert_eq!(value.auto_save()[0].1,AutoSave{enabled:false,read_only:None});
    let before=value.revision();assert!(matches!(value.prepare(Operation::AutoSave("",AutoSave{enabled:true,read_only:None})),Err(Error::Path)));assert_eq!(value.revision(),before);
}
