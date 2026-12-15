//! CPU-owned dynamic BAR1 mappings, preserving GSP's initial mappings.
//! Pool registrations live in RenderBacking/scratch_vram through teardown/reset.
use super::*;
use crate::nvidia_bar1_plan as plan;

impl RetainedDisplay {
    pub(crate) fn render_allocate_cpu_vram(&mut self,bytes:u64,alignment:u64)->Result<(u64,u64,*mut u8),Error> {
        if self.control.failed || bytes==0 || bytes&4095!=0 || alignment<4096 || !alignment.is_power_of_two() {return Err(HostError::Invalid.into());}
        let rounded=bytes.checked_add(65535).ok_or(HostError::Invalid)?&!65535;
        let pool=self.cpu_vram.as_mut().filter(|p|p.live).ok_or(HostError::Unsupported)?;
        self.render.as_ref().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.require_idle()?;
        self.copy.ledger.admit(1)?;
        pool.allocations.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let lease=pool.space.allocate(rounded,alignment.max(65536),pool.physical..pool.physical+pool.plan.bytes,None)
            .map_err(|_|HostError::NoMemory)?;
        let physical=lease.address();
        pool.allocations.push(CpuVramAllocation {id:0,lease});
        self.control.failed=true;
        let cpu=pool.cpu.address(physical-pool.physical,bytes)? as *mut u8;
        // SAFETY: the pinned pool's registration and physical reservation
        // outlive every child. Failure retains its suballocation until reset.
        let (id,va)=unsafe {self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?.channel.attach_vram_sized(
            physical,bytes,alignment,pool.handle,crate::nvidia_gpu_vm::LeafSize::Small4K)?};
        self.copy.ledger.import(Key::Bo(id))?;
        pool.allocations.last_mut().unwrap().id=id;
        self.control.failed=false;Ok((id,va,cpu))
    }
    /// Caller revoked all CPU and command references; native channel checks
    /// fence/FIFO retirement and alias references before releasing the VA.
    pub(super) unsafe fn free_cpu_vram(&mut self,id:u64)->Result<bool,Error> {
        let Some(pool)=self.cpu_vram.as_mut() else {return Ok(false);};
        let Some(index)=pool.allocations.iter().position(|a|a.id==id) else {return Ok(false);};
        if id==0 || !pool.live {return Err(HostError::Denied.into());}
        self.render.as_ref().ok_or(HostError::Invalid)?.channel.require_idle()?;
        self.control.failed=true;
        unsafe {self.render.as_mut().ok_or(HostError::Invalid)?.channel.detach_vram(id,&mut self.copy.ledger)?;}
        let allocation=pool.allocations.swap_remove(index);
        pool.space.release(&allocation.lease).map_err(|_|HostError::Invalid)?;
        self.control.failed=false;Ok(true)
    }

    pub(crate) fn qualify_cpu_vram(&mut self)->Result<(),Error> {
        const BYTES:usize=2*65536;
        let capacity=self.render_vram_capacity()?;
        let pool_bytes=self.cpu_vram.as_ref().ok_or(HostError::Invalid)?.plan.bytes;
        if !matches!(self.render_allocate_cpu_vram(pool_bytes+65536,65536),Err(Error::Host(HostError::NoMemory)))
            || self.render_vram_capacity()?!=capacity {return Err(HostError::Invalid.into());}
        let (mapped,va,cpu)=self.render_allocate_cpu_vram(BYTES as u64,65536)?;
        let cpu=cpu.cast::<u32>();
        let (neighbor,_,neighbor_cpu)=self.render_allocate_cpu_vram(4096,4096)?;
        if neighbor_cpu as usize>=cpu as usize && (neighbor_cpu as usize)<cpu as usize+BYTES {
            return Err(HostError::Invalid.into());
        }
        // SAFETY: independent live suballocation, kept through both copies.
        unsafe {neighbor_cpu.cast::<u32>().write_volatile(0x18ab29cd);}
        let ram=self.render_allocate_memory(BYTES as u64,65536)?;
        let (ram_va,ram_cpu,_)=self.render_memory_map(ram)?;
        let ram_cpu=ram_cpu.cast::<u32>();
        let commands=self.render_allocate_memory(4096,4096)?;
        let (_,command_cpu,_)=self.render_memory_map(commands)?;
        for reverse in [false,true] {
            let pattern=|i:usize|(i as u32).wrapping_mul(0x10204081)^if reverse {0x5aa5c33c}else{0xa55a3cc3};
            let (source,destination,source_cpu,destination_cpu)=if reverse {(ram_va,va,ram_cpu,cpu)}else{(va,ram_va,cpu,ram_cpu)};
            for i in 0..BYTES/4 {
                // SAFETY: both retained private CPU views cover BYTES; no
                // pending submission accesses either buffer during these stores.
                unsafe {source_cpu.add(i).write_volatile(pattern(i));destination_cpu.add(i).write_volatile(0);}
            }
            let words=crate::nvidia_ce::copy_methods(4,crate::nvidia_ce::CopyRect {source,destination,
                source_pitch:BYTES as u32,destination_pitch:BYTES as u32,row_bytes:BYTES as u32,rows:1}).map_err(|_|HostError::Invalid)?;
            for (i,word) in words.into_iter().enumerate() {
                // SAFETY: private 4KiB command allocation, idle channel.
                unsafe {command_cpu.cast::<u32>().add(i).write_volatile(word);}
            }
            // The existing submit path drains CPU WC stores with MFENCE,
            // then waits for engine fences AND FIFO retirement.
            unsafe {self.render_submit_memory(commands,0,60)?;}
            for i in 0..BYTES/4 {
                let expected=pattern(i);
                // SAFETY: completed GPU work; destination view remains owned.
                let observed=unsafe {destination_cpu.add(i).read_volatile()};
                if observed!=expected {return Err(Error::Data {address:destination,word:i,expected,observed});}
            }
        }
        if unsafe {neighbor_cpu.cast::<u32>().read_volatile()}!=0x18ab29cd {return Err(HostError::Invalid.into());}
        // SAFETY: all work retired; free revokes each child GPU VA while the
        // containing pool registration remains pinned for subsequent reuse.
        unsafe {self.render_free_memory(mapped)?;}
        let (reused,_,reused_cpu)=self.render_allocate_cpu_vram(BYTES as u64,65536)?;
        if reused==mapped || reused_cpu!=cpu.cast::<u8>() {return Err(HostError::Invalid.into());}
        unsafe {self.render_free_memory(reused)?;self.render_free_memory(neighbor)?;
            self.render_free_memory(commands)?;self.render_free_memory(ram)?;}
        render_output(b"AluminOS: GPU BAR1 CPU-to-CE/CE-to-CPU bytes=131072 pages=2 verified=1\n");
        Ok(())
    }
    fn bar1_backing(&mut self,bytes:u64)->Result<(u32,u64,u64),Error> {
        let backing=self.render_bootstrap.as_mut().ok_or(HostError::Invalid)?;
        backing.registrations.try_reserve(1).map_err(|_|HostError::NoMemory)?;
        let handle=backing.next_handle;
        if handle>=0xc8000000 {return Err(HostError::NoMemory.into());}
        let lease=backing.heap.allocate(bytes,65536).map_err(|_|HostError::NoMemory)?;
        let physical=lease.address();let bytes=lease.bytes();
        backing.next_handle+=1;backing.registrations.push((handle,lease));
        self.render_request(wire::rm_scanout_memory(self.control.sequence,self.control.client,
            self._rm_state.0,handle,physical,bytes).map_err(Error::GspInit)?)?;
        Ok((handle,physical,bytes))
    }
    pub(super) fn prepare_cpu_vram(&mut self)->Result<(),Error> {
        let context=|stage:&str,error:Error| {
            render_output(alloc::format!("AluminOS: GPU BAR1 failure stage={stage} error={error:?}\n").as_bytes());
            error
        };
        if self.cpu_vram.is_some() {return Err(HostError::Denied.into());}
        let root=self.bar1_root.ok_or(HostError::Unsupported)?;
        let device=self.copy.device;
        let aperture=device.bar_bytes(1).map_err(|e|context("aperture",e.into()))?;
        if aperture>1<<29 || aperture<8<<20 {return Err(HostError::Unsupported.into());}
        let mut pd0=root;let mut seen=[0;3];
        for level in 0..3 {
            seen[level]=pd0;
            let mut words=[0u32;2];read_vram_words(device,pd0,&mut words).map_err(|e|context("root-read",e))?;
            let raw=u64::from(words[0])|(u64::from(words[1])<<32);
            pd0=crate::nvidia_gpu_vm::vram_directory(raw,self.framebuffer_bytes)
                .map_err(|_|HostError::Invalid)?.ok_or(HostError::Unsupported)?;
            if seen[..=level].contains(&pd0) {return Err(HostError::Invalid.into());}
        }
        let count=aperture.div_ceil(2<<20) as usize;
        let mut words=alloc::vec![0u32;count*4];read_vram_words(device,pd0,&mut words).map_err(|e|context("pd0-read",e))?;
        let entries:alloc::vec::Vec<_>=words.chunks_exact(4).map(|w|plan::Pd0 {
            big:u64::from(w[0])|(u64::from(w[1])<<32),small:u64::from(w[2])|(u64::from(w[3])<<32),
        }).collect();
        // Policy budget, bounded by actual BAR size; never consumes its guard.
        let bytes=(aperture/4).min(64<<20)&!((2<<20)-1);
        let (handle,physical,_)=self.bar1_backing(bytes).map_err(|e|context("pool-backing",e))?;
        let (_,tables,table_bytes)=self.bar1_backing(bytes/(2<<20)*4096).map_err(|e|context("table-backing",e))?;
        let plan=plan::plan(&entries,aperture,bytes,2<<20,tables,physical,self.framebuffer_bytes)
            .map_err(|_|HostError::NoMemory)?;
        let mut image=alloc::vec![0u8;table_bytes as usize];
        for leaf in &plan.leaves {
            let offset=(leaf.table-tables) as usize;
            image[offset..offset+4096].copy_from_slice(&plan::leaf_table(leaf).map_err(|_|HostError::Invalid)?);
        }
        upload_scanout_vram(device,(tables,table_bytes),&image).map_err(|e|context("table-upload",e))?;
        let cpu=device.wc_window(1,plan.va,plan.bytes).map_err(|e|context("wc-window",e.into()))?;
        // Retain every capability before the first shared PDE becomes valid.
        let space=crate::nvidia_gpu_va::Space::new(physical..physical+bytes,core::iter::empty()).map_err(|_|HostError::Invalid)?;
        self.cpu_vram=Some(CpuVram {root,pd0,plan,cpu,physical,handle,published:0,live:false,space,allocations:alloc::vec::Vec::new()});
        self.control.failed=true;
        let pool=self.cpu_vram.as_mut().unwrap();
        for write in &pool.plan.writes {
            let mut observed=[0;4];read_vram_words(device,pd0+write.index as u64*16,&mut observed).map_err(|e|context("pde-read",e))?;
            if observed!=[0;4] {
                render_output(alloc::format!("AluminOS: GPU BAR1 failure stage=pde-vacancy index={} expected=[0, 0, 0, 0] observed={observed:x?}\n",write.index).as_bytes());
                return Err(HostError::Denied.into());
            }
            // Increment before publication: uncertain writes remain quarantined.
            pool.published+=1;
            replace_pde(device,pd0+write.index as u64*16,0,write.new_big).map_err(|e|context("pde-publish",e))?;
        }
        invalidate_bar1(device,self.copy.host,root).map_err(|e|context("invalidate",e))?;
        pool.live=true;
        render_output(alloc::format!("AluminOS: GPU BAR1 mapped va={:#x} bytes={} tables={} cpu-wc=1\n",pool.plan.va,pool.plan.bytes,pool.published).as_bytes());
        self.control.failed=false;Ok(())
    }
    pub(super) fn close_cpu_vram(&mut self)->Result<(),Error> {
        let Some(pool)=self.cpu_vram.as_mut() else {return Ok(());};
        if !pool.live {return Err(HostError::Denied.into());}
        // Caller has destroyed GR/video channels and revoked all CPU references.
        self.control.failed=true;
        for write in &pool.plan.writes {
            replace_pde(self.copy.device,pool.pd0+write.index as u64*16,write.new_big,0)?;
        }
        invalidate_bar1(self.copy.device,self.copy.host,pool.root)?;
        pool.live=false;pool.published=0;
        self.cpu_vram.take();
        self.control.failed=false;Ok(())
    }
}

/// Publish only zero->owned or owned->zero transitions. A valid low dword is
/// written last on install and first on removal; the caller serializes BAR1.
fn replace_pde(device:&crate::pci_device::Device<'_>,address:u64,expected:u64,value:u64)->Result<(),Error> {
    if address&15!=0 || address==0 || address>=1<<37 {return Err(HostError::Invalid.into());}
    let mut bus=device.bar_window(0,0x1000,4096)?;let saved=bus.read32(0x700)?;drop(bus);
    let result=(|| {
        let window=(saved&0xfc000000)|((address>>16) as u32);
        let mut bus=device.bar_window(0,0x1000,4096)?;bus.write32(0x700,window)?;
        if bus.read32(0x700)?!=window {return Err(HostError::Mapping.into());}drop(bus);
        let mut aperture=device.bar_window(0,0x700000,65536)?;
        let at=(address&65535) as usize;
        let old=u64::from(aperture.read32(at)?)|(u64::from(aperture.read32(at+4)?)<<32);
        let small=u64::from(aperture.read32(at+8)?)|(u64::from(aperture.read32(at+12)?)<<32);
        let writes=plan::pde_writes(plan::Pd0 {big:old,small},expected,value).map_err(|_|HostError::Denied)?;
        for (offset,word) in writes {aperture.write32(at+offset,word)?;}
        let new=u64::from(aperture.read32(at)?)|(u64::from(aperture.read32(at+4)?)<<32);
        if new!=value {return Err(HostError::Mapping.into());}
        Ok(())
    })();
    let mut bus=device.bar_window(0,0x1000,4096)?;bus.write32(0x700,saved)?;
    if bus.read32(0x700)?!=saved {return Err(HostError::Mapping.into());}
    result
}
fn invalidate_bar1(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,root:u64)->Result<(),Error> {
    if root==0 || root&4095!=0 || root>=1<<37 {return Err(HostError::Invalid.into());}
    let mut port=Falcon {bar:device.bar_window(0,0xb83000,4096)?,host};
    crate::nvidia_falcon::wait(&mut port,0xb0,1<<31,0)?;
    // R615 tu102/dev_vm: FBMEM PDB, HUBTLB_ONLY, ALL_VA, SYS_MEMBAR/ACK.
    port.bar.write32(0xa0,(root>>8) as u32)?;port.bar.write32(0xa4,0)?;
    port.bar.write32(0xb0,(1<<31)|(1<<7)|(1<<6)|4|1)?;
    crate::nvidia_falcon::wait(&mut port,0xb0,1<<31,0)?;
    Ok(())
}
