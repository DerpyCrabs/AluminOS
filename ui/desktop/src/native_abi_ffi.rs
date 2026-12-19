#[allow(unsafe_code)]
mod bindings {
    include!(concat!(env!("OUT_DIR"), "/native_surface_abi_ffi.rs"));
}
pub use bindings::*;

#[test]
fn window_surface_retires_before_provider_detaches() {
    let bounds = NsaRect {
        width: 800,
        height: 600,
        ..Default::default()
    };
    let display = NsaOutput {
        bounds,
        refresh: 60_000,
        workspace: 1,
        count: 1,
        ..Default::default()
    };
    assert!(nsa_display(0, display));
    let key = nsa_install(42, 2, true);
    let id = nsa_window_create(key, 42, bounds);
    let window = nsa_window(key, id);
    let stopped = nsa_stop(key, false);
    let destroyed = nsa_destroy(key, 42, id);
    let detachable = nsa_can_detach(key);
    let retired = nsa_retire_window(key, id, window.surface);
    let uninstalled = nsa_uninstall(key, true, true);
    let torn_down = nsa_teardown();

    assert_ne!(key, 0);
    assert_ne!(id, 0);
    assert_ne!(window.surface, 0);
    assert_eq!((window.id, window.owner, window.bounds), (id, 42, bounds));
    assert!(stopped && destroyed);
    assert!(!detachable);
    assert!(retired && uninstalled && torn_down);
    assert_eq!(nsa_runtime().provider, 0);
}
