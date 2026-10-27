//! The compatibility path must preserve type and trait identity, not wrap them.
use aluminos_libc_native_runtime::native as legacy;
use aluminos_native_services as native;

// Compiled in both directions: an implementation through either path is usable
// by the other without a blanket implementation or duplicate unsafe contract.
#[allow(dead_code)]
fn native_implements_legacy<T: native::NativeServices>() {
    fn needs_legacy<U: legacy::NativeServices>() {}
    needs_legacy::<T>();
}
#[allow(dead_code)]
fn legacy_implements_native<T: legacy::NativeServices>() {
    fn needs_native<U: native::NativeServices>() {}
    needs_native::<T>();
}

#[test]
fn legacy_and_native_paths_have_identical_types() {
    fn legacy_result(value: native::Result<native::TaskId>) -> legacy::Result<legacy::TaskId> {
        value
    }
    fn native_result(value: legacy::Result<legacy::TaskId>) -> native::Result<native::TaskId> {
        value
    }
    assert_eq!(native_result(legacy_result(native::TaskId::assigned(7))).unwrap().get(), 7);
    assert_eq!(native_result(Err(legacy::Error::Denied)), Err(native::Error::Denied));
    assert_eq!(core::any::TypeId::of::<native::OpenOptions>(), core::any::TypeId::of::<legacy::OpenOptions>());
    assert_eq!(core::any::TypeId::of::<native::MappingAccess>(), core::any::TypeId::of::<legacy::MappingAccess>());
}
