use aluminos_derp::native_backend::{Library, BackendError};
use aluminos_filesystem::{resource::ResourceVolume, Filesystem, TransferMode};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};
thread_local! {static FAIL_AT:Cell<usize>=const{Cell::new(0)};}
struct Allocator;
fn reject() -> bool {
    FAIL_AT
        .try_with(|value| {
            let n = value.get();
            if n == 0 {
                return false;
            }
            value.set(n - 1);
            n == 1
        })
        .unwrap_or(false)
}
// SAFETY: forwards exact allocation layouts and pointers to System, except one armed rejection.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if reject() {
            core::ptr::null_mut()
        } else {
            unsafe { System.alloc(l) }
        }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if reject() {
            core::ptr::null_mut()
        } else {
            unsafe { System.realloc(p, l, n) }
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

fn library(editable: bool) -> Library<ResourceVolume> {
    let mut fs = ResourceVolume::empty(1024);
    fs.create_dir("/library").unwrap();
    fs.create_dir("/library/folder").unwrap();
    fs.install_file("/library/folder/notes.txt", b"original").unwrap();
    fs.install_file("/outside.txt", b"outside").unwrap();
    Library::new(fs, "/library", editable).unwrap()
}
#[test]
fn typed_transfer_updates_only_success_revision_and_readers_keep_versions() {
    let mut lib = library(true);
    let old = lib.reader("folder/notes.txt").unwrap();
    let revision = lib.revision();
    lib.transfer_entry("folder", "copied", TransferMode::Copy, false).unwrap();
    assert_eq!(lib.revision(), revision + 1);
    lib.save_text("copied/notes.txt", "changed", None).unwrap();
    lib.transfer_entry("folder", "renamed", TransferMode::Move, false).unwrap();
    assert_eq!(lib.read_text("folder/notes.txt"), Err(BackendError::Missing));
    assert_eq!(lib.read_text("renamed/notes.txt").unwrap().content, "original");
    let mut bytes = [0; 8];
    use aluminos_filesystem::FileReader;
    old.read(0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"original");
    let revision = lib.revision();
    assert_eq!(lib.transfer_entry("renamed", "copied", TransferMode::Move, false), Err(BackendError::Conflict));
    assert_eq!(lib.revision(), revision);
    for path in ["", "/outside.txt", "../outside.txt", "folder/../file"] {
        assert_eq!(lib.transfer_entry("renamed", path, TransferMode::Move, true), Err(BackendError::Path));
        assert_eq!(lib.revision(), revision);
    }
    let mut readonly = library(false);
    assert_eq!(readonly.transfer_entry("folder", "copied", TransferMode::Copy, false), Err(BackendError::ReadOnly));
    assert_eq!(readonly.revision(), 1);
}
#[test]
fn every_transfer_admission_allocation_rejects_without_revision_or_namespace_change() {
    for mode in [TransferMode::Copy, TransferMode::Move] {
        let mut reached = false;
        let mut rejected = 0;
        for allocation in 1..64 {
            let mut lib = library(true);
            let old = lib.reader("folder/notes.txt").unwrap();
            FAIL_AT.with(|v| v.set(allocation));
            let result = lib.transfer_entry("folder", "copied", mode, false);
            let left = FAIL_AT.with(|v| v.replace(0));
            if left != 0 { result.unwrap(); reached = true; break; }
            rejected += 1;
            assert_eq!(result, Err(BackendError::Capacity));
            assert_eq!(lib.revision(), 1);
            assert_eq!(lib.read_text("folder/notes.txt").unwrap().content, "original");
            assert_eq!(lib.entry("copied"), Err(BackendError::Missing));
            lib.transfer_entry("folder", "copied", mode, false).unwrap();
            assert_eq!(lib.revision(), 2);
            drop(lib);
            use aluminos_filesystem::FileReader;
            let mut bytes = [0; 8]; old.read(0, &mut bytes).unwrap();
            assert_eq!(&bytes, b"original");
        }
        assert!(reached && rejected >= 6);
    }
}

mod jobs {
    use super::*;
    use aluminos_derp::{connection::ConnectionGeneration as G,file_jobs::{Jobs,Conflict,Status,Error,Outcome}};
    fn admit(jobs:&mut Jobs,lib:&mut Library<ResourceVolume>,mode:TransferMode,paths:&[&str],destination:&str,conflict:Conflict)->aluminos_derp::file_jobs::Id{
        let paths=paths.iter().map(|s|s.to_string()).collect::<Vec<_>>();let admission=jobs.prepare(lib,mode,&paths,destination,conflict).unwrap();let id=admission.id();jobs.commit(admission).unwrap();id
    }
    #[test]
    fn ancestor_selection_collapses_descendants_despite_intervening_prefix_siblings(){
        for mode in [TransferMode::Copy,TransferMode::Move]{
            let mut lib=library(true);
            lib.create_text("folder-else","sibling").unwrap();
            lib.create_directory("destination").unwrap();
            let mut jobs=Jobs::new();jobs.activate(G(1)).unwrap();
            let id=admit(&mut jobs,&mut lib,mode,&["folder/notes.txt","folder-else","folder"],"destination",Conflict::Ask);
            assert_eq!(jobs.get(id).unwrap().total(),2);
            while let Some(step)=jobs.prepare_step(&mut lib).unwrap(){jobs.execute(&mut lib,step).unwrap();}
            assert_eq!(jobs.get(id).unwrap().status(),Status::Completed);
            assert_eq!(jobs.get(id).unwrap().bytes(),15);
            assert_eq!(lib.read_text("destination/folder/notes.txt").unwrap().content,"original");
            assert_eq!(lib.entry("destination/notes.txt"),Err(BackendError::Missing));
        }
    }
    #[test]
    fn prepared_step_rejects_intervening_source_save_then_reprepares_logical_bytes(){
        let mut lib=library(true);let mut jobs=Jobs::new();jobs.activate(G(2)).unwrap();
        let id=admit(&mut jobs,&mut lib,TransferMode::Copy,&["folder"],"",Conflict::KeepBoth);
        let step=jobs.prepare_step(&mut lib).unwrap().unwrap();assert_eq!(step.logical_bytes(),8);
        lib.save_text("folder/notes.txt","new version",None).unwrap();
        assert_eq!(jobs.execute(&mut lib,step),Err(Error::Stale));assert_eq!(jobs.get(id).unwrap().bytes(),0);assert_eq!(jobs.get(id).unwrap().completed(),0);
        assert_eq!(lib.entry("folder (2)"),Err(BackendError::Missing));
        let step=jobs.prepare_step(&mut lib).unwrap().unwrap();assert_eq!(step.logical_bytes(),11);assert_eq!(jobs.execute(&mut lib,step),Ok(Outcome::Committed));
        let job=jobs.get(id).unwrap();assert_eq!(job.status(),Status::Completed);assert_eq!(job.bytes(),11);assert_eq!(job.completed(),1);
        assert_eq!(lib.read_text("folder (2)/notes.txt").unwrap().content,"new version");
    }
    #[test]
    fn conflicts_skip_replace_keep_both_and_cancel_are_real_per_item_operations(){
        let mut lib=library(true);let mut jobs=Jobs::new();jobs.activate(G(1)).unwrap();
        let id=admit(&mut jobs,&mut lib,TransferMode::Copy,&["folder/notes.txt"],"folder",Conflict::Ask);
        assert!(jobs.prepare_step(&mut lib).unwrap().is_none());assert_eq!(jobs.get(id).unwrap().status(),Status::Conflict);
        jobs.decide(id,Conflict::KeepBoth,false).unwrap();let step=jobs.prepare_step(&mut lib).unwrap().unwrap();assert_eq!(step.destination(),"folder/notes (2).txt");jobs.execute(&mut lib,step).unwrap();assert_eq!(jobs.get(id).unwrap().bytes(),8);
        let id=admit(&mut jobs,&mut lib,TransferMode::Copy,&["folder/notes.txt"],"folder",Conflict::Skip);
        assert!(jobs.prepare_step(&mut lib).unwrap().is_none());assert_eq!(jobs.get(id).unwrap().status(),Status::Completed);assert_eq!(jobs.get(id).unwrap().skipped(),1);assert_eq!(jobs.get(id).unwrap().bytes(),0);
        lib.save_text("folder/notes (2).txt","replacement",None).unwrap();
        lib.create_directory("destination").unwrap();lib.create_text("destination/notes.txt","old").unwrap();let old=lib.reader("destination/notes.txt").unwrap();
        let id=admit(&mut jobs,&mut lib,TransferMode::Move,&["folder/notes.txt"],"destination",Conflict::Replace);
        let step=jobs.prepare_step(&mut lib).unwrap().unwrap();jobs.execute(&mut lib,step).unwrap();assert_eq!(jobs.get(id).unwrap().bytes(),8);assert_eq!(old.bytes(),b"old");
        let id=admit(&mut jobs,&mut lib,TransferMode::Copy,&["destination/notes.txt"],"",Conflict::Ask);
        let step=jobs.prepare_step(&mut lib).unwrap().unwrap();jobs.cancel(id).unwrap();assert_eq!(jobs.execute(&mut lib,step),Err(Error::Stale));assert_eq!(jobs.get(id).unwrap().status(),Status::Cancelled);assert_eq!(lib.entry("notes.txt"),Err(BackendError::Missing));
        jobs.stop(G(1));jobs.activate(G(2)).unwrap();assert!(jobs.get(id).is_none());assert_eq!(jobs.cancel(id),Err(Error::Stale));
    }
    #[test]
    fn every_job_admission_allocation_failure_keeps_id_namespace_and_records_unchanged(){
        let paths=vec!["folder".to_string(),"folder/notes.txt".to_string(),"folder".to_string()];let mut reached=false;let mut rejected=0;
        for allocation in 1..120{
            let mut lib=library(true);let mut jobs=Jobs::new();jobs.activate(G(2)).unwrap();
            FAIL_AT.with(|v|v.set(allocation));let result=jobs.prepare(&mut lib,TransferMode::Copy,&paths,"",Conflict::KeepBoth);let left=FAIL_AT.with(|v|v.replace(0));
            if left!=0{let admission=result.unwrap();assert_eq!(admission.id().serial(),1);jobs.commit(admission).unwrap();assert_eq!(jobs.records().len(),1);assert_eq!(jobs.records()[0].total(),1);reached=true;break;}
            rejected+=1;assert!(matches!(result,Err(Error::Capacity)|Err(Error::Backend(BackendError::Capacity))));assert!(jobs.records().is_empty());assert_eq!(lib.revision(),1);
            let retry=jobs.prepare(&mut lib,TransferMode::Copy,&paths,"",Conflict::KeepBoth).unwrap();assert_eq!(retry.id().serial(),1);jobs.commit(retry).unwrap();
        }assert!(reached&&rejected>=6);
    }
    #[test]
    fn stale_steps_reject_replace_namespace_change_and_generation_stop_without_clearing_clipboard_work(){
        let mut lib=library(true);let mut jobs=Jobs::new();jobs.activate(G(3)).unwrap();
        let id=admit(&mut jobs,&mut lib,TransferMode::Copy,&["folder/notes.txt"],"",Conflict::Ask);
        let step=jobs.prepare_step(&mut lib).unwrap().unwrap();
        lib.remove_entry("folder/notes.txt").unwrap();lib.create_text("folder/notes.txt","recreated").unwrap();
        assert_eq!(jobs.execute(&mut lib,step),Err(Error::Stale));assert_eq!(lib.entry("notes.txt"),Err(BackendError::Missing));
        let step=jobs.prepare_step(&mut lib).unwrap().unwrap();lib.create_directory("other").unwrap();
        assert_eq!(jobs.execute(&mut lib,step),Err(Error::Stale));assert_eq!(jobs.get(id).unwrap().completed(),0);
        let step=jobs.prepare_step(&mut lib).unwrap().unwrap();jobs.stop(G(3));jobs.activate(G(4)).unwrap();assert_eq!(jobs.execute(&mut lib,step),Err(Error::Stale));assert!(jobs.records().is_empty());
    }
    #[test]
    fn every_step_preparation_allocation_failure_preserves_job_and_namespace_then_retry(){
        let mut reached=false;let mut rejected=0;
        for allocation in 1..160{
            let mut lib=library(true);let mut jobs=Jobs::new();jobs.activate(G(2)).unwrap();let id=admit(&mut jobs,&mut lib,TransferMode::Copy,&["folder"],"",Conflict::KeepBoth);
            FAIL_AT.with(|v|v.set(allocation));let result=jobs.prepare_step(&mut lib);let left=FAIL_AT.with(|v|v.replace(0));
            if left!=0{assert!(result.unwrap().is_some());reached=true;break;}
            rejected+=1;assert!(matches!(result,Err(Error::Capacity)|Err(Error::Backend(BackendError::Capacity))));assert_eq!(jobs.get(id).unwrap().status(),Status::Queued);assert_eq!(jobs.get(id).unwrap().bytes(),0);assert_eq!(lib.revision(),1);
            let step=jobs.prepare_step(&mut lib).unwrap().unwrap();jobs.execute(&mut lib,step).unwrap();assert_eq!(jobs.get(id).unwrap().bytes(),8);
        }assert!(reached&&rejected>=10);
    }
    #[test]
    fn each_execute_allocation_failure_records_accurate_failure_without_namespace_or_byte_commit(){
        let mut reached=false;let mut rejected=0;
        for allocation in 1..80{
            let mut lib=library(true);let mut jobs=Jobs::new();jobs.activate(G(2)).unwrap();let id=admit(&mut jobs,&mut lib,TransferMode::Copy,&["folder"],"",Conflict::KeepBoth);let step=jobs.prepare_step(&mut lib).unwrap().unwrap();
            FAIL_AT.with(|v|v.set(allocation));let result=jobs.execute(&mut lib,step);let left=FAIL_AT.with(|v|v.replace(0));
            if left!=0{assert_eq!(result,Ok(Outcome::Committed));assert_eq!(jobs.get(id).unwrap().bytes(),8);reached=true;break;}
            rejected+=1;assert_eq!(result,Ok(Outcome::Failed(BackendError::Capacity)));let job=jobs.get(id).unwrap();assert_eq!(job.status(),Status::Failed);assert_eq!(job.completed(),0);assert_eq!(job.bytes(),0);assert_eq!(job.errors()[0].error,BackendError::Capacity);assert_eq!(lib.revision(),1);assert_eq!(lib.entry("folder (2)"),Err(BackendError::Missing));
        }assert!(reached&&rejected>=6);
    }

    #[test]
    fn source_removed_after_admission_fails_job_without_spinning_or_false_completion(){
        let mut lib=library(true);let mut jobs=Jobs::new();jobs.activate(G(2)).unwrap();let id=admit(&mut jobs,&mut lib,TransferMode::Copy,&["folder/notes.txt"],"",Conflict::Ask);
        lib.remove_entry("folder/notes.txt").unwrap();assert!(jobs.prepare_step(&mut lib).unwrap().is_none());let job=jobs.get(id).unwrap();assert_eq!(job.status(),Status::Failed);assert_eq!(job.bytes(),0);assert_eq!(job.completed(),0);assert_eq!(job.errors()[0].error,BackendError::Missing);assert!(jobs.prepare_step(&mut lib).unwrap().is_none());
    }

}

mod path_preferences{
    use super::*;
    use aluminos_derp::preferences::{Preferences,Operation,PathChange,ViewMode,AutoSave,CommitError};
    fn preferences()->Preferences{let mut value=Preferences::new();for op in [Operation::ViewMode("",ViewMode::Grid),Operation::ViewMode("folder",ViewMode::List),Operation::AutoSave("folder/notes.txt",AutoSave{enabled:false,read_only:Some(true)}),Operation::AutoSave("folder2/note",AutoSave{enabled:true,read_only:None})]{let update=value.prepare(op).unwrap();value.commit(update).unwrap();}value}
    #[test]
    fn each_metadata_preparation_allocation_rejection_preserves_policy_revision_and_retry(){
        let mut reached=false;let mut rejected=0;
        for allocation in 1..160{
            let value=preferences();let revision=value.revision();FAIL_AT.with(|v|v.set(allocation));let result=value.prepare(Operation::Paths(PathChange::Move{source:"folder",destination:"renamed",replace:false}));let left=FAIL_AT.with(|v|v.replace(0));
            if left!=0{result.unwrap();reached=true;break;}rejected+=1;assert!(matches!(result,Err(aluminos_derp::Error::Capacity)));assert_eq!(value.revision(),revision);assert_eq!(value.modes()[1].0,"folder");assert_eq!(value.auto_save()[0].0,"folder/notes.txt");assert_eq!(value.auto_save()[0].1.read_only,Some(true));assert!(value.prepare(Operation::Paths(PathChange::Remove("folder"))).is_ok());
        }assert!(reached&&rejected>=10);
    }
    #[test]
    fn storage_capacity_rollback_returns_metadata_draft_and_retries_same_owned_transaction(){
        let mut reached=false;let mut rejected=0;
        for allocation in 1..80{
            let mut lib=library(true);let reader=lib.reader("folder/notes.txt").unwrap();let mut value=preferences();let revision=value.revision();let update=value.prepare(Operation::Paths(PathChange::Move{source:"folder",destination:"renamed",replace:false})).unwrap();
            FAIL_AT.with(|v|v.set(allocation));let result=value.commit_with(update,||lib.transfer_entry("folder","renamed",TransferMode::Move,false));let left=FAIL_AT.with(|v|v.replace(0));
            if left!=0{result.unwrap();assert!(value.auto_save().iter().any(|(path,_)|path=="renamed/notes.txt"));reached=true;break;}
            rejected+=1;let update=match result{Err(CommitError::Operation{error:BackendError::Capacity,update})=>update,other=>panic!("unexpected result: {other:?}")};assert_eq!(value.revision(),revision);assert_eq!(lib.revision(),1);assert_eq!(value.auto_save()[0].0,"folder/notes.txt");assert_eq!(lib.reader("folder/notes.txt").unwrap().bytes().as_ptr(),reader.bytes().as_ptr());
            value.commit_with(update,||lib.transfer_entry("folder","renamed",TransferMode::Move,false)).unwrap();assert!(value.auto_save().iter().any(|(path,_)|path=="renamed/notes.txt"));assert_eq!(value.auto_save().iter().find(|(path,_)|path=="renamed/notes.txt").unwrap().1.read_only,Some(true));assert_eq!(reader.bytes(),b"original");
        }assert!(reached&&rejected>=6);
    }
}

mod retained_targets{
    use super::*;use aluminos_derp::{Windows,Target,Kind,Error as AppError,path_targets::{Mutation,CommitError}};
    use aluminos_desktop::{Desktop,shell::Registry};use aluminos_scene::Rect;
    fn windows()->(Windows,Desktop,Registry,aluminos_derp::ViewId){let mut desktop=Desktop::new(1024,768).unwrap();let mut registry=Registry::new(1);let mut windows=Windows::memory_backed("native").unwrap();let id=windows.open(&mut desktop,&mut registry,Target::new("folder/notes.txt",Kind::Text,true).unwrap(),Rect{x:20,y:40,width:640,height:480}).unwrap();let view=windows.view(&registry,id).unwrap();windows.ready(&registry,view).unwrap();(windows,desktop,registry,view)}
    #[test]
    fn every_retained_target_draft_allocation_rejects_without_state_change_or_namespace_escape(){
        let mut reached=false;let mut rejected=0;
        for allocation in 1..64{
            let(mut windows,_desktop,registry,view)=windows();FAIL_AT.with(|v|v.set(allocation));let result=windows.prepare_path_change("native",Mutation::Move{source:"folder",destination:"renamed",replace:false});let left=FAIL_AT.with(|v|v.replace(0));
            if left!=0{assert_eq!(result.unwrap().affected(),1);reached=true;break;}rejected+=1;assert!(matches!(result,Err(AppError::Capacity)));assert_eq!(windows.target(&registry,view).unwrap().path,"folder/notes.txt");assert_eq!(windows.app_for_view(&registry,view).unwrap().0,1);
        }assert!(reached&&rejected>=6);
        let(mut windows,_,_,_)=windows();FAIL_AT.with(|v|v.set(1));let result=windows.prepare_path_change("other",Mutation::Remove("folder"));let left=FAIL_AT.with(|v|v.replace(0));assert_eq!(left,1);assert!(matches!(result,Err(AppError::Namespace)));
    }
    #[test]
    fn actual_atomic_storage_failure_returns_exact_target_draft_and_retains_reader_then_retries(){
        let mut reached=false;let mut rejected=0;
        for allocation in 1..80{
            let(mut windows,_desktop,registry,view)=windows();let mut lib=library(true);let reader=lib.reader("folder/notes.txt").unwrap();let update=windows.prepare_path_change("native",Mutation::Move{source:"folder",destination:"renamed",replace:false}).unwrap();
            FAIL_AT.with(|v|v.set(allocation));let result=windows.commit_path_change_with(update,||lib.transfer_entry("folder","renamed",TransferMode::Move,false));let left=FAIL_AT.with(|v|v.replace(0));
            if left!=0{result.unwrap();assert_eq!(windows.target(&registry,view).unwrap().path,"renamed/notes.txt");reached=true;break;}
            rejected+=1;let update=match result{Err(CommitError::Operation{error:BackendError::Capacity,update})=>update,other=>panic!("unexpected result {other:?}")};assert_eq!(windows.target(&registry,view).unwrap().path,"folder/notes.txt");assert_eq!(lib.reader("folder/notes.txt").unwrap().bytes().as_ptr(),reader.bytes().as_ptr());
            windows.commit_path_change_with(update,||lib.transfer_entry("folder","renamed",TransferMode::Move,false)).unwrap();let target=windows.target(&registry,view).unwrap();assert_eq!(target.path,"renamed/notes.txt");assert!(target.reader);assert_eq!(reader.bytes(),b"original");
        }assert!(reached&&rejected>=6);
    }
}
