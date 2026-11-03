// SPDX-License-Identifier: MIT
//! Errors at Mesa's C stream boundary. No Rust std or host errno ABI dependency.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Os(i32),
    InvalidInput(&'static str),
}

pub type Result<T> = core::result::Result<T, Error>;

unsafe extern "C" {
    fn aluminos_mesa_errno() -> core::ffi::c_int;
}

impl Error {
    pub fn last_os_error() -> Self {
        // The C runtime owns errno (including its thread-local storage).
        Self::Os(unsafe { aluminos_mesa_errno() })
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Os(code) => write!(f, "Mesa C stream error: errno {code}"),
            Self::InvalidInput(message) => f.write_str(message),
        }
    }
}

impl core::error::Error for Error {}
