use aluminos_derp::{preferences::*,Error};
#[test]
fn typed_updates_are_prepared_atomically_and_stale_drafts_cannot_overwrite(){
    let mut value=Preferences::new();assert!(value.modes().is_empty());let first=value.prepare(Operation::ViewMode("",ViewMode::List)).unwrap();assert!(value.modes().is_empty());assert_eq!(value.revision(),1);let stale=value.prepare(Operation::ViewMode("",ViewMode::Grid)).unwrap();value.commit(first).unwrap();assert_eq!(value.modes(),&[(String::new(),ViewMode::List)]);let revision=value.revision();assert_eq!(value.commit(stale),Err(Error::State));assert_eq!(value.revision(),revision);assert_eq!(value.modes()[0].1,ViewMode::List);
    let saved=value.prepare(Operation::AutoSave("notes.txt",AutoSave{enabled:true,read_only:Some(false)})).unwrap();value.commit(saved).unwrap();assert_eq!(value.auto_save()[0].1.read_only,Some(false));let saved=value.prepare(Operation::AutoSave("notes.txt",AutoSave{enabled:false,read_only:None})).unwrap();value.commit(saved).unwrap();assert_eq!(value.auto_save()[0].1,AutoSave{enabled:false,read_only:None});
    let before=value.revision();assert!(matches!(value.prepare(Operation::AutoSave("",AutoSave{enabled:true,read_only:None})),Err(Error::Path)));assert_eq!(value.revision(),before);
}

#[test]
fn prepared_path_move_keeps_editor_policy_and_component_boundaries_with_atomic_storage_commit(){
    use std::cell::Cell;
    let mut value=Preferences::new();
    for operation in [Operation::ViewMode("Old",ViewMode::List),Operation::Sort("Old/sub",Sort{field:SortField::Size,direction:Direction::Descending}),Operation::AutoSave("Old/note.txt",AutoSave{enabled:false,read_only:Some(true)}),Operation::AutoSave("Old2/note.txt",AutoSave{enabled:true,read_only:None}),Operation::AutoSave("New/note.txt",AutoSave{enabled:true,read_only:Some(false)})]{let update=value.prepare(operation).unwrap();value.commit(update).unwrap();}
    let revision=value.revision();let change=PathChange::Move{source:"Old",destination:"New",replace:false};let update=value.prepare(Operation::Paths(change)).unwrap();
    assert_eq!(value.revision(),revision);assert_eq!(update.value().modes()[0].0,"New");assert_eq!(update.value().sorts()[0].0,"New/sub");assert_eq!(update.value().auto_save().iter().find(|(path,_)|path=="New/note.txt").unwrap().1.read_only,Some(true));assert!(update.value().auto_save().iter().any(|(path,_)|path=="Old2/note.txt"));
    let failed=value.commit_with(update,||Err::<(),_>(7));assert!(matches!(failed,Err(CommitError::Operation{error:7,..})));assert_eq!(value.revision(),revision);assert_eq!(value.modes()[0].0,"Old");
    let stale=value.prepare(Operation::Paths(change)).unwrap();let current=value.prepare(Operation::ViewMode("else",ViewMode::Grid)).unwrap();value.commit(current).unwrap();let called=Cell::new(false);assert!(matches!(value.commit_with(stale,||{called.set(true);Ok::<(),()>(())}),Err(CommitError::Stale(_))));assert!(!called.get());
    let update=value.prepare(Operation::Paths(change)).unwrap();value.commit_with(update,||Ok::<(),()>(())).unwrap();assert_eq!(value.modes()[0].0,"New");
    let removed=value.prepare(Operation::Paths(PathChange::Remove("New"))).unwrap();value.commit(removed).unwrap();assert!(value.auto_save().iter().all(|(path,_)|path!="New/note.txt"));assert!(value.auto_save().iter().any(|(path,_)|path=="Old2/note.txt"));
}

#[test]
fn path_maps_match_copied_normalization_and_replacement_collision_rules(){
    for replace in [false,true]{
        let mut value=Preferences::new();
        for(path,enabled)in[("Old\\note.txt",false),("New/note.txt",true),("New/unmatched",true),("Older/note.txt",true)]{let update=value.prepare(Operation::AutoSave(path,AutoSave{enabled,read_only:Some(!enabled)})).unwrap();value.commit(update).unwrap();}
        let update=value.prepare(Operation::Paths(PathChange::Move{source:"Old",destination:"New",replace})).unwrap();value.commit(update).unwrap();
        assert_eq!(value.auto_save().iter().find(|(path,_)|path=="New/note.txt").unwrap().1,AutoSave{enabled:false,read_only:Some(true)});
        assert!(value.auto_save().iter().all(|(path,_)|!path.starts_with("Old\\")));assert!(value.auto_save().iter().any(|(path,_)|path=="Older/note.txt"));assert_eq!(value.auto_save().iter().any(|(path,_)|path=="New/unmatched"),!replace);
        let revision=value.revision();for(source,destination)in[("","New"),("Old","Old/child"),("Old/child","Old"),("../Old","New")]{assert!(matches!(value.prepare(Operation::Paths(PathChange::Move{source,destination,replace:false})),Err(Error::Path)));assert_eq!(value.revision(),revision);}
    }
}
