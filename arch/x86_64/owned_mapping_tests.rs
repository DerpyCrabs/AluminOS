//! Numeric exclusive-arena model. Rc is a test-only publication/fault-injection
//! alias; one synchronous caller owns every operation and no hardware runs.
use super::paging::{Format,Snapshot};
use aluminos_memory::{Manifest,Mapping,MemoryKind,Permissions,PhysAddr,PhysRange,VirtAddr,VirtRange};
use aluminos_memory::tables::*;
use std::{cell::{Cell,RefCell},rc::Rc};

fn format()->Format {
    Format::new(Snapshot{physical_bits:48,pat:6,normal_slot:0,device_slot:1,
        nx:true,pat_supported:true,cr0:0x80010001,cr4:32,efer:0xd00,
        uniform_wb_mtrrs:true}).unwrap().with_stable_ad()
}
#[derive(Clone)]
struct Store { pages:Rc<RefCell<Vec<[u64;512]>>>, reads:Rc<Cell<usize>> }
impl TableStore for Store {
    fn capacity(&self)->usize {self.pages.borrow().len()}
    fn physical_address(&self,id:TableId)->Result<PhysAddr,TableError> {
        if id.0>=self.capacity(){return Err(TableError::Storage);}
        Ok(PhysAddr::new((id.0 as u64+1)*4096))
    }
    fn read(&self,id:TableId,slot:usize)->Result<u64,TableError> {
        self.reads.set(self.reads.get()+1);
        self.pages.borrow().get(id.0).and_then(|p|p.get(slot)).copied().ok_or(TableError::Storage)
    }
    fn write(&mut self,id:TableId,slot:usize,word:u64)->Result<(),TableError> {
        *self.pages.borrow_mut().get_mut(id.0).and_then(|p|p.get_mut(slot)).ok_or(TableError::Storage)?=word;Ok(())
    }
}
type Owner=OwnedTables<Store,Format,64,8>;
fn mapping(va:u64,pa:u64,pages:u64,p:Permissions)->Mapping {
    Mapping::new(VirtRange::new(VirtAddr::new(va),pages*4096).unwrap(),
        PhysRange::new(PhysAddr::new(pa),pages*4096).unwrap(),p,MemoryKind::Normal).unwrap()
}
fn fixture(pages:u64)->(Owner,Store,Mapping) {
    let store=Store{pages:Rc::new(RefCell::new(vec![[0;512];64])),reads:Rc::new(Cell::new(0))};
    let initial=mapping(0x400000,0x1000000,pages,Permissions::ReadWrite);
    let mut manifest=Manifest::new();manifest.insert(initial).unwrap();
    let verified=build(store.clone(),format(),manifest).unwrap().verify().unwrap();
    // SAFETY: the synchronous numeric model above; publication is its sole writer.
    let owner=unsafe {Owner::admit(verified)}.unwrap();
    (owner,store,initial)
}
fn publish<const W:usize>(plan:OwnedPlan<'_,Store,Format,64,8,W>,store:&mut Store,damage:bool)->Result<InspectionReport,TableError> {
    // SAFETY: exact synchronous publication in the numeric model. `damage`
    // deliberately violates that obligation to exercise post-store quarantine.
    unsafe {plan.publish(|writes| {
        for w in writes {
            assert_eq!(store.read(w.table,w.slot)?,w.expected);
            if w.expected!=0 {store.write(w.table,w.slot,0)?;}
            store.write(w.table,w.slot,if damage {w.value^0x40} else {w.value})?;
        }
        Ok(())
    })}
}

#[test]
fn stable_descriptors_are_fixed_points_of_hardware_ad_updates_and_reject_clearing() {
    let f=format();let c=f.root_context(0);
    for level in 0..3 {
        let raw=f.encode_table(level,PhysAddr::new(0x1000)).unwrap();
        assert_eq!(raw|0x20,raw);
        assert!(f.decode(level,raw,c).is_ok());
        assert!(f.decode(level,raw&!0x20,c).is_err());
    }
    for p in [Permissions::ReadOnly,Permissions::ReadWrite,Permissions::ReadExecute] {
        let raw=f.encode_leaf(PhysAddr::new(0x2000),p,MemoryKind::Normal).unwrap();
        assert_eq!(raw|0x60,raw);
        assert!(f.decode(3,raw,c).is_ok());
        for bit in [0x20,0x40] {assert!(f.decode(3,raw&!bit,c).is_err());}
    }
    assert!(matches!(f.decode(3,0,c),Ok(Decoded::Invalid)));
}

#[test]
fn incremental_map_protect_unmap_reads_the_changed_path_and_finishes_with_a_full_audit() {
    let (mut owner,mut store,initial)=fixture(8191);
    let rw=mapping(initial.virtual_range().end().get(),0x8000000,1,Permissions::ReadWrite);
    store.reads.set(0);
    publish(owner.prepare_extension::<16>(rw).unwrap(),&mut store,false).unwrap();
    assert!(store.reads.get()<64,"unrelated leaves must not be walked: {}",store.reads.get());
    let ro=mapping(rw.virtual_range().start().get(),rw.physical_range().start().get(),1,Permissions::ReadOnly);
    publish(owner.prepare_change::<16>(rw,Some(Permissions::ReadOnly)).unwrap(),&mut store,false).unwrap();
    publish(owner.prepare_change::<16>(ro,None).unwrap(),&mut store,false).unwrap();
    assert!(owner.intentions_vacant(rw.virtual_range()).unwrap());
    assert_eq!(owner.audit().unwrap().leaf_pages,8191);
}

#[test]
fn changed_ad_bit_in_publication_poisoned_the_owner_instead_of_being_ignored() {
    let (mut owner,mut store,initial)=fixture(1);
    assert!(publish(owner.prepare_change::<16>(initial,Some(Permissions::ReadOnly)).unwrap(),&mut store,true).is_err());
    assert!(!owner.is_healthy());
    assert!(owner.audit().is_err());
    assert!(owner.prepare_change::<16>(initial,None).is_err());
}
