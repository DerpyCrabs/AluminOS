// SPDX-License-Identifier: MIT
use crate::io;
unsafe extern "C" {
    fn aluminos_libc_v1_Read(fd: i32, buffer: *mut u8, count: usize, done: *mut isize) -> i32;
    fn aluminos_libc_v1_Write(fd: i32, buffer: *const u8, count: usize, done: *mut isize) -> i32;
}
fn completed(status: i32, done: isize, capacity: usize) -> io::Result<usize> {
    if status != 0 { return Err(io::Error::from_raw_os_error(status)); }
    if done < 0 || done as usize > capacity {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid native I/O byte count"));
    }
    Ok(done as usize)
}
pub struct Stdin;
pub struct Stdout;
pub struct Stderr;
impl Stdin { pub const fn new() -> Self { Self } }
impl Stdout { pub const fn new() -> Self { Self } }
impl Stderr { pub const fn new() -> Self { Self } }
impl io::Read for Stdin {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut done = 0;
        // The personality retains the descriptor; only this buffer is borrowed.
        let status = unsafe { aluminos_libc_v1_Read(0, buffer.as_mut_ptr(), buffer.len(), &mut done) };
        completed(status, done, buffer.len())
    }
}
fn write(fd: i32, buffer: &[u8]) -> io::Result<usize> {
    let mut done = 0;
    let status = unsafe { aluminos_libc_v1_Write(fd, buffer.as_ptr(), buffer.len(), &mut done) };
    completed(status, done, buffer.len())
}
impl io::Write for Stdout {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> { write(1, buffer) }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
impl io::Write for Stderr {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> { write(2, buffer) }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
pub const STDIN_BUF_SIZE: usize = 1024;
pub fn is_ebadf(error: &io::Error) -> bool { error.raw_os_error() == Some(9) }
pub fn panic_output() -> Option<Stderr> { Some(Stderr::new()) }
