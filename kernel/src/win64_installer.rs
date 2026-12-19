#![forbid(unsafe_code)]

extern crate alloc;

use alloc::{string::String, vec::Vec};
use aluminos_win64::{
    derpl_ffi::nsis_installer::{Entry, wns_install, wns_manifest, wns_package},
    nsis::Session,
};

const FILE: u32 = 1;
const FETCH: u32 = 8;
const MARKER: u32 = 9;
const LAUNCH: u32 = 10;
const OPTIONAL: u32 = 13;
const FAIL: u32 = 14;
const HASH: u32 = 16;
const NO_EXE: u32 = 18;

fn write(plan: &Session, entry: Entry, error: &'static str) -> Result<(), &'static str> {
    let path = plan.text(entry.name).map_err(|_| error)?;
    let bytes = plan.read(entry.data).map_err(|_| error)?;
    if !crate::win64_runtime::write_ext4_file_opt(&path, &bytes) && entry.kind == FILE {
        return Err(error);
    }
    Ok(())
}

fn fetch(plan: &Session, entry: Entry) -> Result<Vec<u8>, &'static str> {
    let error = "steam-invalid-request";
    let host = plan.text(entry.name).map_err(|_| error)?;
    let path = plan.text(entry.data).map_err(|_| error)?;
    let timeout = u32::try_from(entry.offset).map_err(|_| error)?;
    crate::application_runtime::log_line(format_args!(
        "AluminOS: steam-bootstrap fetching https://{host}{path}"
    ));
    crate::win64_winhttp::fetch_https_bytes(&host, &path, timeout)
}

fn install_package(plan: &Session, entry: Entry) -> Result<usize, &'static str> {
    let digest = plan
        .read(entry.extra)
        .map_err(|_| "steam-invalid-request")?;
    let result = wns_package(&fetch(plan, entry)?, &digest);
    let package = Session::open(result).map_err(|_| match result.error {
        HASH => "steam-package-sha256-mismatch",
        _ => "steam-zip-extract-failed",
    })?;
    for file in package.entries() {
        if file.kind != FILE {
            return Err("steam-zip-extract-failed");
        }
        write(&package, file, "steam-write-file-failed")?;
    }
    Ok(result.count)
}

fn install_steam_win64(manifest: &[u8]) -> Result<String, &'static str> {
    let error = "steam-manifest-parse-failed";
    let plan = Session::open(wns_manifest(manifest, 1)).map_err(|_| error)?;
    let mut installed_files = 0;
    for entry in plan.entries() {
        match entry.kind {
            OPTIONAL | MARKER => write(&plan, entry, "steam-write-file-failed")?,
            FETCH => installed_files += install_package(&plan, entry)?,
            LAUNCH => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: steam-bootstrap complete files={installed_files}"
                ));
                return plan.text(entry.name).map_err(|_| error);
            }
            _ => return Err(error),
        }
    }
    Err(error)
}

pub(crate) fn install_pe32_nsis(
    installer_path: &str,
    pe_bytes: &[u8],
) -> Result<String, &'static str> {
    crate::application_runtime::log_line(format_args!(
        "AluminOS: nsis-install start path={installer_path} bytes={}",
        pe_bytes.len()
    ));
    let error = "nsis-extract-failed";
    let plan =
        Session::open(wns_install(installer_path.as_bytes(), pe_bytes, 0)).map_err(|_| error)?;
    for entry in plan.entries() {
        match entry.kind {
            FILE | OPTIONAL => write(&plan, entry, "nsis-write-file-failed")?,
            FETCH => return install_steam_win64(&fetch(&plan, entry)?),
            LAUNCH => return plan.text(entry.name).map_err(|_| error),
            FAIL if entry.flags == NO_EXE => return Err("nsis-no-pe64-executable"),
            _ => return Err(error),
        }
    }
    Err(error)
}
