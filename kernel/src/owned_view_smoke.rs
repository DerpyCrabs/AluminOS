//! Finite native mapping exercise, shared by the two production backends.
use crate::{arch::{memory::{Active, owned::{Access, Layout}}, runtime::Runtime}, frame_owner::Frames};

/// # Safety
/// Sole bootstrap task on the retained 1 MiB stack, no foreign users or
/// callbacks. Frames, Active and Runtime have the same permanent owner. Caller
/// fails closed on error and keeps all owners retained. No access survives unmap.
#[inline(never)]
pub unsafe fn run(frames: &'static Frames, active: &mut Active, runtime: &mut Runtime) -> Result<(), &'static str> {
    let roots = active.roots();
    let mut pages = frames.allocate(3, 1).map_err(|_| "owned smoke allocation")?;
    pages.as_bytes_mut().fill(0x35);
    let mut view = runtime.map_owned(active, pages, Layout::Guarded).map_err(|_| "owned smoke map")?;
    let address = view.address();
    runtime.protect_owned(active, &mut view, Access::ReadOnly).map_err(|_| "owned smoke read-only")?;
    // SAFETY: exact live three-page view; read is allowed under RO and RW.
    // Volatile access forces translation after the completed ARM BBM/CR3 reload.
    unsafe {
        for offset in [0, 4096, 12287] {
            if ((address + offset) as *const u8).read_volatile() != 0x35 { return Err("owned smoke RO data"); }
        }
    }
    runtime.protect_owned(active, &mut view, Access::ReadWrite).map_err(|_| "owned smoke read-write")?;
    // SAFETY: exact live RW view, exclusive owner; no HHDM slice exists.
    unsafe { (address as *mut u8).write_volatile(0x79); }
    let pages = runtime.unmap_owned(active, view).map_err(|_| "owned smoke unmap")?;
    if pages.as_bytes()[0] != 0x79 { return Err("owned smoke retained backing"); }
    let view = runtime.map_owned(active, pages, Layout::Guarded).map_err(|_| "owned smoke reuse")?;
    if view.address() != address { return Err("owned smoke virtual reuse"); }
    let pages = runtime.unmap_owned(active, view).map_err(|_| "owned smoke final unmap")?;
    drop(pages);
    #[cfg(feature="test-browser-google")]
    {
        let pages=frames.allocate(3,1).map_err(|_|"aligned smoke allocation")?;
        let view=runtime.map_owned(active,pages,Layout::aligned(256*1024)?).map_err(|_|"aligned smoke map")?;
        let aligned=view.address();
        if aligned%(256*1024)!=0 || view.bytes()!=3*4096{return Err("aligned smoke exact geometry");}
        // SAFETY: exclusive live RW mapping, exact three-page bounds. This
        // forces actual translated access at both ends before retiring the view.
        unsafe {
            (aligned as *mut u8).write_volatile(0x53);
            ((aligned+12287) as *mut u8).write_volatile(0x97);
            if (aligned as *const u8).read_volatile()!=0x53{return Err("aligned smoke access");}
        }
        let pages=runtime.unmap_owned(active,view).map_err(|_|"aligned smoke unmap")?;
        if pages.as_bytes()[0]!=0x53 || pages.as_bytes()[12287]!=0x97{return Err("aligned smoke backing");}
        let view=runtime.map_owned(active,pages,Layout::aligned(256*1024)?).map_err(|_|"aligned smoke reuse")?;
        if view.address()!=aligned{return Err("aligned smoke exact reuse");}
        drop(runtime.unmap_owned(active,view).map_err(|_|"aligned smoke final unmap")?);
    }
    if arch_block_pages()>1 {
        // The earlier small view retained an empty first L3 table. Verify its
        //512-page fallback, two fresh block interiors and an exact trailing page on
        // the real retained root, before any C++ browser code is activated.
        let block_pages=arch_block_pages();
        let count=3*block_pages+1;
        let before=active.report();
        let pages=frames.allocate_view(count).map_err(|_|"block smoke allocation")?;
        if pages.range().start().get()%(block_pages*4096)!=0{return Err("block smoke physical alignment");}
        let mut view=runtime.map_owned(active,pages,Layout::Plain).map_err(|_|"block smoke map")?;
        let address=view.address();
        if view.bytes()!=count*4096 || address%(block_pages*4096)!=0
            || active.report().block_read_write!=before.block_read_write+2 {
            return Err("block smoke exact geometry/report");
        }
        // SAFETY: sole live exact RW/RO view; access remains within each page.
        // No backing alias is borrowed until completed unmap returns its owner.
        unsafe {
            for page in 0..count {
                let p=(address+page*4096) as *mut u8;
                p.write_volatile((page%251) as u8);
                p.add(4095).write_volatile((page%251) as u8);
            }
            runtime.protect_owned(active,&mut view,Access::ReadOnly).map_err(|_|"block smoke RO")?;
            if active.report().block_read_only!=before.block_read_only+2
                || active.report().block_read_write!=before.block_read_write {
                return Err("block smoke RO report");
            }
            for page in 0..count {
                let p=(address+page*4096) as *const u8;
                if p.read_volatile()!=(page%251) as u8 || p.add(4095).read_volatile()!=(page%251) as u8 {
                    return Err("block smoke RO contents");
                }
            }
            runtime.protect_owned(active,&mut view,Access::ReadWrite).map_err(|_|"block smoke RW")?;
            ((address+count*4096-1) as *mut u8).write_volatile(0xe7);
        }
        let pages=runtime.unmap_owned(active,view).map_err(|_|"block smoke unmap")?;
        if pages.as_bytes()[count as usize*4096-1]!=0xe7
            || active.report().block_leaves!=before.block_leaves
            || active.report().leaf_pages!=before.leaf_pages {
            return Err("block smoke retirement");
        }
        drop(pages);
    }
    if active.roots() != roots { return Err("owned smoke roots"); }
    Ok(())
}

fn arch_block_pages()->u64 { crate::arch::memory::owned::PREFERRED_ALIGNMENT_PAGES }
