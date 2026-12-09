//! Native Win64 PE32 NSIS installer & official Steam Win64 CDN bootstrapper.
//!
//! When a user opens a downloaded 32-bit NSIS installer (such as official
//! `SteamSetup.exe` from `store.steampowered.com/about/`) in DerpBird, this
//! module safely extracts its NSIS payload (`aluminos_win64::nsis`) and, for
//! Valve's Steam bootstrapper, fetches the official `steam_client_win64` VDF
//! manifest and SHA-256-verified `.zip` packages from Valve's CDN into
//! `/native/win64/Steam/`, then returns the extracted native 64-bit `steam.exe`.
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use aluminos_win64::nsis::{
    ExecutableKind, classify_executable, extract_nsis, extract_zip, parse_steam_manifest,
};
use sha2::{Digest, Sha256};

const MAX_NSIS_EXTRACT_BYTES: usize = 64 * 1024 * 1024;
const MAX_ZIP_EXTRACT_BYTES: usize = 512 * 1024 * 1024;
const STEAM_CDN_HOST: &str = "client-update.fastly.steamstatic.com";
const STEAM_MANIFEST_PATH: &str = "/steam_client_win64";
const STEAM_INSTALL_DIR: &str = "/native/win64/Steam";

fn sha256_matches_hex(data: &[u8], expected_hex: &str) -> bool {
    if expected_hex.len() != 64 {
        return false;
    }
    let digest = Sha256::digest(data);
    let mut expected = [0u8; 32];
    let bytes = expected_hex.as_bytes();
    for i in 0..32 {
        let Some(hi) = hex_nibble(bytes[i * 2]) else {
            return false;
        };
        let Some(lo) = hex_nibble(bytes[i * 2 + 1]) else {
            return false;
        };
        expected[i] = (hi << 4) | lo;
    }
    digest.as_slice() == expected
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn sanitize_stem(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or("app");
    let stem = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base);
    let mut out = String::new();
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        }
    }
    if out.is_empty() {
        String::from("app")
    } else {
        out
    }
}

fn install_steam_win64() -> Result<String, &'static str> {
    crate::application_runtime::log_line(format_args!(
        "AluminOS: steam-bootstrap fetching https://{STEAM_CDN_HOST}{STEAM_MANIFEST_PATH}"
    ));
    let manifest_bytes =
        crate::win64_winhttp::fetch_https_bytes(STEAM_CDN_HOST, STEAM_MANIFEST_PATH, 30_000)?;
    let manifest_text =
        core::str::from_utf8(&manifest_bytes).map_err(|_| "steam-manifest-invalid-utf8")?;
    let manifest =
        parse_steam_manifest(manifest_text).map_err(|_| "steam-manifest-parse-failed")?;
    crate::application_runtime::log_line(format_args!(
        "AluminOS: steam-bootstrap version={} packages={}",
        manifest.version,
        manifest.packages.len()
    ));

    let manifest_dest = format!("{STEAM_INSTALL_DIR}/package/steam_client_win64");
    let _ = crate::win64_runtime::write_ext4_file_opt(&manifest_dest, &manifest_bytes);

    let mut installed_files = 0usize;
    for pkg in &manifest.packages {
        let url_path = format!("/{}", pkg.file);
        crate::application_runtime::log_line(format_args!(
            "AluminOS: steam-bootstrap download pkg={} file={} expected_bytes={}",
            pkg.key, pkg.file, pkg.size
        ));
        let zip_bytes =
            crate::win64_winhttp::fetch_https_bytes(STEAM_CDN_HOST, &url_path, 120_000)?;
        if !pkg.sha256_hex.is_empty() && !sha256_matches_hex(&zip_bytes, &pkg.sha256_hex) {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: steam-bootstrap sha256-mismatch pkg={}",
                pkg.key
            ));
            return Err("steam-package-sha256-mismatch");
        }
        let entries =
            extract_zip(&zip_bytes, MAX_ZIP_EXTRACT_BYTES).map_err(|_| "steam-zip-extract-failed")?;
        for entry in entries {
            let rel = entry.name.trim_start_matches('/');
            if rel.is_empty() || rel.split('/').any(|seg| seg == "..") {
                continue;
            }
            let dest = format!("{STEAM_INSTALL_DIR}/{rel}");
            if !crate::win64_runtime::write_ext4_file_opt(&dest, &entry.data) {
                return Err("steam-write-file-failed");
            }
            installed_files += 1;
        }
    }

    let installed_marker = format!("{STEAM_INSTALL_DIR}/package/steam_client_win64.installed");
    let _ = crate::win64_runtime::write_ext4_file_opt(
        &installed_marker,
        manifest.version.as_bytes(),
    );
    crate::application_runtime::log_line(format_args!(
        "AluminOS: steam-bootstrap complete version={} files={installed_files}",
        manifest.version
    ));
    Ok(format!("{STEAM_INSTALL_DIR}/steam.exe"))
}

/// Handles a downloaded 32-bit PE32 NSIS installer and returns the path of the
/// extracted/bootstrapped native 64-bit PE32+ executable to launch.
pub(crate) fn install_pe32_nsis(
    installer_path: &str,
    pe_bytes: &[u8],
) -> Result<String, &'static str> {
    crate::application_runtime::log_line(format_args!(
        "AluminOS: nsis-install start path={installer_path} bytes={}",
        pe_bytes.len()
    ));
    let archive =
        extract_nsis(pe_bytes, MAX_NSIS_EXTRACT_BYTES).map_err(|_| "nsis-extract-failed")?;
    crate::application_runtime::log_line(format_args!(
        "AluminOS: nsis-install extracted files={} steam_bootstrapper={}",
        archive.files.len(),
        archive.is_steam_bootstrapper
    ));

    if archive.is_steam_bootstrapper {
        for file in &archive.files {
            if file.name.ends_with(".txt") {
                let dest = format!("{STEAM_INSTALL_DIR}/{}", file.name);
                let _ = crate::win64_runtime::write_ext4_file_opt(&dest, &file.data);
            }
        }
        return install_steam_win64();
    }

    let app_dir = format!("/native/win64/Apps/{}", sanitize_stem(installer_path));
    let mut launch_target: Option<String> = None;
    for file in &archive.files {
        let rel = file.name.trim_start_matches('/');
        if rel.is_empty() || rel.split('/').any(|seg| seg == "..") {
            continue;
        }
        let dest = format!("{app_dir}/{rel}");
        if !crate::win64_runtime::write_ext4_file_opt(&dest, &file.data) {
            return Err("nsis-write-file-failed");
        }
        if launch_target.is_none()
            && rel.len() > 4
            && rel[rel.len() - 4..].eq_ignore_ascii_case(".exe")
            && matches!(classify_executable(&file.data), ExecutableKind::Pe64)
        {
            launch_target = Some(dest);
        }
    }
    launch_target.ok_or("nsis-no-pe64-executable")
}
