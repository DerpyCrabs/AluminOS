use aluminos_nvme::{queue::Pair, wire::{Command, Completion}, Error};
fn command() -> Command { Command::new(2, 0xffff, 1) }
fn done(cid: u16, head: u16, phase: bool) -> Completion {
    Completion { result: 0, sq_head: head, sq_id: 1, cid, status: 0, phase }
}
#[test]
fn out_of_order_completions_free_only_their_payload_owner() {
    let mut q = Pair::<3>::new(1,4).unwrap();
    let a=q.submit(command()).unwrap(); let b=q.submit(command()).unwrap(); let c=q.submit(command()).unwrap();
    assert_eq!(q.submit(command()),Err(Error::Busy));
    assert_eq!(q.complete(done(2,3,true)).unwrap().unwrap().owner,c.owner);
    let d=q.submit(command()).unwrap();assert_eq!((d.sq_index,d.tail,d.owner),(3,0,c.owner));
    assert_eq!(q.complete(done(1,3,true)).unwrap().unwrap().owner,b.owner);
    assert_eq!(q.complete(done(0,0,true)).unwrap().unwrap().owner,a.owner);
    let receipt=q.complete(done(3,0,true)).unwrap().unwrap();
    assert_eq!((receipt.owner,receipt.cq_head),(d.owner,0));
    assert!(!q.phase());assert_eq!(q.pending(),0);
}
#[test]
fn phase_wraps_and_cid_wrap_never_confuse_empty_with_ready() {
    let mut q=Pair::<2>::new(1,3).unwrap();
    for n in 0..140000u64 {
        let s=q.submit(command()).unwrap();let cid=(s.command.0[0]>>16) as u16;
        assert_eq!(cid,n as u16);assert_eq!(s.sq_index,(n%3) as u16);
        assert!(q.complete(done(cid,s.tail,!q.phase())).unwrap().is_none());
        assert_eq!(q.pending(),1);
        let mut c=done(cid,s.tail,q.phase()); c.status=if n%5==0 {0x4001} else {0};
        let receipt=q.complete(c).unwrap().unwrap();assert_eq!(receipt.completion.status,c.status);
        assert_eq!(q.cq_index(),((n+1)%3) as u16);
        assert_eq!(q.phase(),((n+1)/3)%2==0);
        assert_eq!(q.pending(),0);
    }
}
#[test]
fn bad_completion_preserves_every_owner_and_poison_is_terminal() {
    for kind in 0..5 {
        let mut q=Pair::<3>::new(1,4).unwrap();q.submit(command()).unwrap();q.submit(command()).unwrap();
        let mut c=done(0,2,true);
        match kind {0=>c.cid=55,1=>c.sq_id=2,2=>c.sq_head=4,3=>c.sq_head=3,_=>c.sq_head=0}
        assert_eq!(q.complete(c),Err(Error::Completion));assert_eq!(q.pending(),2);
        assert_eq!(q.cq_index(),0);assert!(q.phase());
        assert_eq!(q.submit(command()),Err(Error::Controller));
        assert_eq!(q.complete(done(0,2,true)),Err(Error::Controller));assert_eq!(q.pending(),2);
    }
}
#[test]
fn duplicate_receipt_cannot_release_a_new_owner() {
    let mut q=Pair::<2>::new(1,4).unwrap();let old=q.submit(command()).unwrap();
    q.complete(done(0,1,true)).unwrap();let new=q.submit(command()).unwrap();
    assert_eq!(old.owner,new.owner);assert_ne!(old.command.0[0],new.command.0[0]);
    assert_eq!(q.complete(done(0,1,true)),Err(Error::Completion));assert_eq!(q.pending(),1);
}
#[test]
fn sq_head_progress_does_not_imply_command_completion() {
    let mut q=Pair::<3>::new(1,4).unwrap();q.submit(command()).unwrap();q.submit(command()).unwrap();q.submit(command()).unwrap();
    q.complete(done(0,3,true)).unwrap();q.submit(command()).unwrap();
    // The controller consumed all old entries, but the other two DMA owners
    // are retained until their own completion, so no fourth owner is admitted.
    assert_eq!(q.pending(),3);assert_eq!(q.submit(command()),Err(Error::Busy));
}
#[test]
fn cid_wrap_skips_a_long_running_command() {
    let mut q=Pair::<2>::new(1,4).unwrap();let retained=q.submit(command()).unwrap();
    let mut last_head=0;
    for n in 1..=65536u32 {
        let s=q.submit(command()).unwrap();let cid=(s.command.0[0]>>16) as u16;
        assert_ne!(cid,0);assert_ne!(s.owner,retained.owner);
        assert_eq!(cid,if n==65536 {1} else {n as u16});
        last_head=s.tail;q.complete(done(cid,s.tail,q.phase())).unwrap();
        assert_eq!(q.pending(),1);
    }
    assert_eq!(q.complete(done(0,last_head,q.phase())).unwrap().unwrap().owner,retained.owner);
    assert_eq!(q.pending(),0);
}
#[test]
fn queue_sizes_include_full_wire_range_but_always_reserve_an_empty_slot() {
    assert!(Pair::<0>::new(1,4).is_err());
    let mut bounded = Pair::<4>::new(1,4).unwrap();
    assert_eq!(bounded.capacity(), 3);
    for _ in 0..3 { bounded.submit(Command::new(2,0,1)).unwrap(); }
    assert_eq!(bounded.submit(Command::new(2,0,1)), Err(Error::Busy));
    for entries in [0,1,65537,u32::MAX] { assert!(Pair::<1>::new(1,entries).is_err()); }
    for entries in [2,3,16,65536] { assert!(Pair::<1>::new(1,entries).is_ok()); }
}
