// SPDX-License-Identifier: MIT
use crate::{io, memstream::MemStream};

unsafe extern "C" {
    fn aluminos_mesa_test_errno(value: core::ffi::c_int);
}

#[test]
fn preserves_c_runtime_error_code() {
    unsafe { aluminos_mesa_test_errno(1234) };
    assert_eq!(io::Error::last_os_error(), io::Error::Os(1234));
    unsafe { aluminos_mesa_test_errno(0) };
}

#[test]
fn invalid_offset_keeps_stream_usable() {
    let mut stream = MemStream::new().unwrap();
    assert!(matches!(stream.seek(u64::MAX), Err(io::Error::InvalidInput(_))));
    stream.seek(0).unwrap();
    assert_eq!(stream.take().unwrap(), &[]);
    stream.reset().unwrap();
    assert_eq!(stream.take_utf8_string_lossy().unwrap(), "");
}

#[test]
fn growing_stream_seek_take_and_reset() {
    let mut stream = MemStream::new().unwrap();
    let bytes = alloc::vec![b'x'; 65536];
    let written = unsafe {
        crate::bindings::compiler_rs_fwrite(bytes.as_ptr().cast(), 1, bytes.len(), stream.c_file())
    };
    assert_eq!(written, bytes.len());
    stream.flush().unwrap();
    assert_eq!(stream.position(), bytes.len());
    stream.seek(32768).unwrap();
    assert_eq!(stream.take().unwrap(), bytes[..32768]);
    assert_eq!(stream.position(), 0);
    let invalid_utf8 = [b'a', 0xff, b'b'];
    assert_eq!(unsafe {
        crate::bindings::compiler_rs_fwrite(invalid_utf8.as_ptr().cast(), 1,
                                          invalid_utf8.len(), stream.c_file())
    }, invalid_utf8.len());
    assert_eq!(stream.take_utf8_string_lossy().unwrap(), "a\u{fffd}b");
    assert_eq!(stream.position(), 0);
}
