#[allow(unsafe_code)]
mod bindings {
    include!(concat!(env!("OUT_DIR"), "/wayland_server_ffi.rs"));
}
pub use bindings::*;

#[test]
fn display_sync_completes_and_releases_callback() {
    let server = wls_create(800, 600, 1, 77, 123);
    let client = wls_connect(server);
    // wl_display.sync on object 1, with callback object 2.
    let sync = [1, 0, 0, 0, 0, 0, 12, 0, 2, 0, 0, 0];
    let accepted = wls_feed(client, &sync, &[]);
    let mut rights = [0; 2];
    let mut done = [0; 12];
    let mut deleted = [0; 12];
    let done_len = wls_read(client, &mut done, &mut rights);
    let deleted_len = wls_read(client, &mut deleted, &mut rights);
    let disconnected = wls_disconnect(client, &mut []);
    let destroyed = wls_destroy(server, &mut []);

    assert_ne!(server, 0);
    assert_ne!(client, 0);
    assert_eq!(accepted, 1);
    assert_eq!(done_len, done.len());
    assert_eq!(&done[..8], &[2, 0, 0, 0, 0, 0, 12, 0]);
    assert_eq!(deleted_len, deleted.len());
    assert_eq!(deleted, [1, 0, 0, 0, 1, 0, 12, 0, 2, 0, 0, 0]);
    assert_eq!((disconnected, destroyed), (0, 0));
    assert_eq!(wls_connect(server), 0);
}
