//! Offline inventory. "registered" means the loader can bind a name, not
//! that the implementation is complete. Neither PE code nor DLLs are run.
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
use aluminos_win64::{
    abi::{UcrtApi, is_crt_dll, is_vulkan_dll},
    extended_abi::{ExtendedWin32Api, canonical_system_dll},
    pe::{ImportSymbol, PeImage},
    system_abi::unavailable,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use aluminos_win64::exports;

macro_rules! named {
    ($dll:expr, $name:expr, $($($lib:literal)|+ => { $($pattern:pat => $addr:expr,)* },)*) => {
        false $(|| ( ($($dll.eq_ignore_ascii_case($lib))||+) && matches!($name, $($pattern)|*) ))*
    };
}

macro_rules! fixed_names {
    ($(($result:expr; $($name:ident($($arg:ident),*)),+ $(,)? ))*) => {
        fn fixed(name: &str) -> bool {
            matches!(name, $($(stringify!($name))|+)|*)
        }
    };
}
aluminos_win64::win64_fixed_exports!(fixed_names);

fn binding(dll: &str, name: &str) -> &'static str {
    if let Some(host) = exports::forwarded_library(dll, name) {
        return binding(host, name);
    }
    let stem = canonical_system_dll(dll);
    if let Some(ord) = name.strip_prefix('#') {
        return match ord
            .parse()
            .ok()
            .and_then(|o| ExtendedWin32Api::lookup_ordinal(dll, o))
        {
            Some(api) if fixed(&format!("{api:?}")) => "fixed",
            Some(_) => "registered",
            None => "missing",
        };
    }
    if is_vulkan_dll(dll) || aluminos_win64::win64_software_graphics_exports!(named, stem, name) {
        return "driver";
    }
    if is_crt_dll(dll) {
        return if name == "_beginthreadex"
            || UcrtApi::lookup(name).is_some()
            || aluminos_win64::win64_crt_exports!(named, "ucrtbase", name)
        {
            "registered"
        } else {
            "missing"
        };
    }
    if aluminos_win64::win64_gdi_exports!(named, stem, name)
        || aluminos_win64::win64_winsock_exports!(named, stem, name)
        || (stem.eq_ignore_ascii_case("advapi32") && name == "SystemFunction036")
    {
        return "registered";
    }
    match exports::lookup(dll, name) {
        Some(exports::Api::Extended(api)) if fixed(&format!("{api:?}")) => "fixed",
        Some(exports::Api::Core(api)) if fixed(&format!("{api:?}")) => "fixed",
        Some(exports::Api::Extended(_) | exports::Api::Core(_) | exports::Api::System(_)) => {
            "registered"
        }
        None if aluminos_win64::win64_audio_exports!(named, stem, name)
            || aluminos_win64::win64_extended_exports!(named, stem, name) =>
        {
            "registered"
        }
        None if unavailable(dll, name).is_some() => "unavailable",
        None => "missing",
    }
}

#[derive(Default)]
struct Demand {
    eager: BTreeSet<String>,
    delay: BTreeSet<String>,
    sdk: BTreeSet<String>,
    declarations: BTreeSet<String>,
    failures: BTreeMap<String, usize>,
    misses: usize,
}

#[derive(Default)]
struct Inventory {
    imports: BTreeMap<(String, String), Demand>,
    providers: BTreeMap<(String, String), BTreeSet<String>>,
    skipped: BTreeMap<String, String>,
    dll_misses: BTreeMap<String, usize>,
    fixed_calls: BTreeSet<String>,
    images: usize,
}

fn symbol(sym: ImportSymbol<'_>) -> String {
    match sym {
        ImportSymbol::Name(name) => name.to_owned(),
        ImportSymbol::Ordinal(n) => format!("#{n}"),
    }
}

fn files(path: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if path.is_file() {
        out.push(path.to_owned());
    } else {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if !entry.file_type()?.is_symlink() {
                files(&entry.path(), out)?;
            }
        }
    }
    Ok(())
}

fn machine(bytes: &[u8]) -> Option<u16> {
    if !bytes.starts_with(b"MZ") {
        return None;
    }
    let off = u32::from_le_bytes(bytes.get(60..64)?.try_into().ok()?) as usize;
    let header = bytes.get(off..)?.strip_prefix(b"PE\0\0")?;
    Some(u16::from_le_bytes(header.get(..2)?.try_into().ok()?))
}

impl Inventory {
    fn image(&mut self, path: &Path) -> Result<()> {
        let bytes = fs::read(path)?;
        let file = path.display().to_string();
        if let Some(machine) = machine(&bytes) {
            if machine != aluminos_win64::pe::IMAGE_FILE_MACHINE_AMD64 {
                let reason = match machine {
                    0x14c => "x86 (32-bit)".to_owned(),
                    0xaa64 => "ARM64".to_owned(),
                    other => format!("machine {other:#x}"),
                };
                self.skipped.insert(file, reason);
                return Ok(());
            }
        }
        let pe = match PeImage::parse(&bytes) {
            Ok(pe) => pe,
            Err(e) => {
                self.skipped.insert(file, format!("{e:?}"));
                return Ok(());
            }
        };
        self.images += 1;
        if let Some(exports) = &pe.exports {
            let dll = path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_ascii_lowercase();
            for entry in &exports.entries {
                for name in std::iter::once(format!("#{}", entry.ordinal)).chain(entry.name.clone())
                {
                    self.providers
                        .entry((dll.clone(), name))
                        .or_default()
                        .insert(file.clone());
                }
            }
        }
        for delay in [false, true] {
            let descriptors = match pe.file_imports(delay) {
                Ok(items) => items,
                Err(err) => {
                    self.skipped
                        .insert(file.clone(), format!("imports (delay={delay}): {err:?}"));
                    continue;
                }
            };
            for import in descriptors {
                for sym in import.symbols {
                    let demand = self
                        .imports
                        .entry((import.dll.to_ascii_lowercase(), symbol(sym)))
                        .or_default();
                    let callers = if delay {
                        &mut demand.delay
                    } else {
                        &mut demand.eager
                    };
                    callers.insert(file.clone());
                }
            }
        }
        Ok(())
    }

    fn sdk(&mut self, root: &Path) -> Result<()> {
        let mut paths = Vec::new();
        files(root, &mut paths)?;
        let mut count = 0;
        for path in paths {
            if path.file_name().is_none_or(|s| s != "mod.rs") {
                continue;
            }
            let module = path
                .parent()
                .unwrap()
                .strip_prefix(root)?
                .display()
                .to_string();
            let text = fs::read_to_string(&path)?;
            let mut x64 = true;
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with("#[") {
                    if line.contains("target_arch") {
                        x64 &= line.contains("\"x86_64\"");
                    }
                    continue;
                }
                if std::mem::replace(&mut x64, true) && line.starts_with("windows_link::link!(") {
                    let (dll, name) = sdk_export(line)
                        .ok_or_else(|| format!("unknown link syntax in {}", path.display()))?;
                    let demand = self
                        .imports
                        .entry((dll.to_ascii_lowercase(), name.to_owned()))
                        .or_default();
                    demand.sdk.insert(module.clone());
                    let (_, signature) = line.split_once(" fn ").unwrap();
                    demand
                        .declarations
                        .insert(signature.trim_end_matches(");").to_owned());
                    count += 1;
                }
            }
        }
        if count == 0 {
            return Err(
                "expected windows-sys src/Windows/Win32 with windows_link::link! declarations"
                    .into(),
            );
        }
        Ok(())
    }

    fn journal(&mut self, file: &Path) -> Result<()> {
        for line in BufReader::new(fs::File::open(file)?).split(b'\n') {
            let bytes = line?;
            let line = String::from_utf8_lossy(&bytes);
            self.event(&line);
        }
        Ok(())
    }

    fn event(&mut self, line: &str) {
        if let Some((_, rest)) = line.split_once("win64-api-error dll=") {
            let mut fields = rest.split_ascii_whitespace();
            let (Some(dll), Some(api), Some(kind), Some(code)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return;
            };
            let (Some(api), Some(kind), Some(code)) = (
                api.strip_prefix("name="),
                kind.strip_prefix("selector="),
                code.strip_prefix("error="),
            ) else {
                return;
            };
            let (Some(kind), Some(code)) = (kind.parse::<u64>().ok(), code.parse::<u32>().ok())
            else {
                return;
            };
            if code != 0
                && !api.is_empty()
                && api.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                let demand = self
                    .imports
                    .entry((dll.to_ascii_lowercase(), api.to_owned()))
                    .or_default();
                *demand
                    .failures
                    .entry(format!("selector={kind:#x} error={code}"))
                    .or_default() += 1;
            }
        } else if let Some((_, rest)) = line.split_once("win64-fixed-call name=") {
            if let Some(name) = rest
                .split_ascii_whitespace()
                .next()
                .filter(|name| fixed(name))
            {
                self.fixed_calls.insert(name.to_owned());
            }
        } else if let Some((_, rest)) = line.split_once("win64-gpa-miss dll=") {
            let mut parts = rest.split_ascii_whitespace();
            let (Some(dll), Some(field)) = (parts.next(), parts.next()) else {
                return;
            };
            let name = if let Some(sym) = field.strip_prefix("sym=") {
                sym.to_owned()
            } else if let Some(ord) = field.strip_prefix("ordinal=") {
                format!("#{ord}")
            } else {
                return;
            };
            self.imports
                .entry((dll.to_ascii_lowercase(), name))
                .or_default()
                .misses += 1;
        } else if let Some((_, rest)) = line.split_once("win64-dll-error name=") {
            if let Some((dll, _)) = rest.split_once(" stage=read") {
                if !dll.contains(char::is_whitespace) {
                    *self.dll_misses.entry(dll.to_ascii_lowercase()).or_default() += 1;
                }
            }
        }
    }

    fn report(self) -> serde_json::Value {
        let mut totals: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
        let mut rows = Vec::new();
        let mut by_module: BTreeMap<String, BTreeMap<&str, usize>> = BTreeMap::new();
        for (key, demand) in self.imports {
            let providers = self.providers.get(&key);
            let (dll, name) = key;
            let status = match binding(&dll, &name) {
                "missing" if providers.is_some() => "pe-candidate",
                status => status,
            };
            for module in &demand.sdk {
                *by_module
                    .entry(module.clone())
                    .or_default()
                    .entry(status)
                    .or_default() += 1;
            }
            for (source, present) in [
                ("sdk", !demand.sdk.is_empty()),
                ("ordinary", !demand.eager.is_empty()),
                ("delayed", !demand.delay.is_empty()),
                ("observed-miss", demand.misses != 0),
                ("observed-error", !demand.failures.is_empty()),
                (
                    "observed-fixed",
                    status == "fixed" && self.fixed_calls.contains(&name),
                ),
            ] {
                if present {
                    *totals.entry(source).or_default().entry(status).or_default() += 1;
                }
            }
            rows.push(json!({"dll":dll, "name":name, "binding":status, "isolated_gate":aluminos_win64::isolated::lookup(&dll,&name).is_some(), "ordinary":demand.eager,
                "delayed":demand.delay, "sdk":demand.sdk, "declarations":demand.declarations, "observed_misses":demand.misses, "observed_errors":demand.failures, "providers":providers}));
        }
        json!({"counts":totals, "sdk_modules":by_module, "images":self.images, "skipped":self.skipped,
            "observed_dll_misses":self.dll_misses, "observed_fixed_calls":self.fixed_calls, "symbols":rows})
    }
}

// Microsoft windows-sys 0.61 projects Win32 metadata to link declarations.
// A third string gives the native link name, e.g. SystemFunction036.
fn sdk_export(line: &str) -> Option<(&str, &str)> {
    let (prefix, signature) = line
        .strip_prefix("windows_link::link!(")?
        .split_once(" fn ")?;
    let fields = prefix.split_ascii_whitespace().collect::<Vec<_>>();
    let dll = fields.first()?.strip_prefix('"')?.strip_suffix('"')?;
    let name = match fields.as_slice() {
        [_, _] => signature.split_once('(')?.0.trim_start_matches("r#"),
        [_, _, alias] => alias.strip_prefix('"')?.strip_suffix('"')?,
        _ => return None,
    };
    Some((dll, name))
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let usage = "cargo win64-audit [--sdk windows-sys/src/Windows/Win32] [--log serial.log] [EXE|DLL|DIRECTORY ...]";
    if args.is_empty() {
        return Err(usage.into());
    }
    let mut inventory = Inventory::default();
    let mut paths = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--sdk" => inventory.sdk(Path::new(args.next().ok_or(usage)?))?,
            "--log" => inventory.journal(Path::new(args.next().ok_or(usage)?))?,
            _ if arg.starts_with('-') => return Err(usage.into()),
            _ => files(Path::new(arg), &mut paths)?,
        }
    }
    paths.sort();
    paths.dedup();
    for path in paths {
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "exe" | "dll" | "cpl" | "ocx") {
            inventory.image(&path)?;
        }
    }
    serde_json::to_writer(std::io::stdout().lock(), &inventory.report())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registration_and_supported_operations_are_independent() {
        let mut inventory = Inventory::default();
        for code in [0, 50, 50] {
            inventory.event(&format!("AluminOS: win64-api-error dll=KERNEL32.dll name=UpdateProcThreadAttribute selector=131085 error={code}"));
        }
        inventory.event("win64-api-error dll=example.dll name=invalid selector=abc error=50");
        inventory.event("win64-gpa-miss dll=example.dll ordinal=42");
        inventory.event("win64-fixed-call name=SetThreadDescription pid=2");
        let report = inventory.report();
        assert_eq!(report["counts"]["observed-error"]["registered"], 1);
        assert_eq!(report["symbols"][0]["name"], "#42");
        assert_eq!(
            report["symbols"][1]["observed_errors"]["selector=0x2000d error=50"],
            2
        );
        assert_eq!(report["observed_fixed_calls"][0], "SetThreadDescription");
    }

    #[test]
    fn reports_foreign_architecture_and_rejects_short_headers() {
        let mut bytes = [0u8; 70];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..].copy_from_slice(b"PE\0\0\x4c\x01");
        assert_eq!(machine(&bytes), Some(0x14c));
        assert_eq!(machine(&bytes[..69]), None);
    }
    #[test]
    fn resolves_real_names_and_distinguishes_explicit_absence() {
        assert_eq!(binding("DXGI.DLL", "CreateDXGIFactory1"), "driver");
        assert_eq!(binding("d3d11.dll", "D3D11CreateDevice"), "driver");
        assert_eq!(binding("dxgi.dll", "D3D11CreateDevice"), "missing");
        assert_eq!(
            binding("api-ms-win-core-handle-l1-1-0.dll", "DuplicateHandle"),
            "registered"
        );
        assert_eq!(binding("winmm.dll", "waveOutOpen"), "registered");
        assert_eq!(binding("other.dll", "waveOutOpen"), "missing");
        assert_eq!(binding("wevtapi.dll", "EvtClose"), "unavailable");
        assert_eq!(binding("kernel32.dll", "SetThreadDescription"), "fixed");
        assert_eq!(binding("powrprof.dll", "CallNtPowerInformation"), "fixed");
        assert_eq!(binding("user32.dll", "GetDC"), "registered");
        assert_eq!(binding("ws2_32.dll", "WSASetEvent"), "registered");
        assert_eq!(
            sdk_export(
                r#"windows_link::link!("advapi32.dll" "system" "SystemFunction036" fn RtlGenRandom());"#
            ),
            Some(("advapi32.dll", "SystemFunction036"))
        );
    }
}
