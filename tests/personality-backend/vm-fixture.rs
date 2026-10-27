// Appended only to the isolated Spark x86 copy. Real parameters, never executed.
// Keep opt-in code reachable for object inspection without fabricated admission.
#[unsafe(no_mangle)]
pub unsafe fn personality_vm_admit_fixture(
    backend: &mut personality_backend::Backend,
    admission: personality_backend::VmAdmission,
) -> aluminos_libc_native_runtime::native::Result<()> {
    unsafe { backend.configure_vm(admission) }
}
#[unsafe(no_mangle)]
pub fn personality_vm_allocate_fixture(
    backend: &personality_backend::Backend, pages: usize,
) -> aluminos_libc_native_runtime::native::Result<personality_backend::NativePages> {
    aluminos_libc_native_runtime::native::NativeServices::allocate_pages(backend,pages)
}
