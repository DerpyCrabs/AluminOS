// Included in the native kernel owner to retain private capability fields.
impl BootstrapHost {
    /// Architecture-owned native route setup only. The local mask and
    /// primary foreground admission precede this short controller borrow;
    /// no foreign callback, source config access, allocation wait or reentry.
    pub(crate) fn with_service_runtime<R>(&self,operation:impl FnOnce(&mut crate::arch::runtime::Runtime)->core::result::Result<R,crate::arch::runtime::Error>)
        ->core::result::Result<R,crate::arch::runtime::Error>{
        if crate::arch::runtime::current_cpu_index()!=Some(0)||crate::arch::runtime::host_mask_depth()==0{return Err(crate::arch::runtime::Error::ChangedState);}
        self.with(|s|{
            if s.irq_depth!=0||s.work_depth!=0{return Err(crate::arch::runtime::Error::ChangedState);}
            let result=operation(s.runtime);if result.is_err(){s.poisoned=true;}result
        })
    }
}
