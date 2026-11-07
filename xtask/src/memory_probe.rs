use crate::{Arch, Verdict};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryCase {
    Capacity,
    MalformedTable,
    WriteText,
    WriteRodata,
    ExecuteData,
    RetiredAlias,
}
impl MemoryCase {
    pub const POST: [Self; 4] = [Self::WriteText, Self::WriteRodata, Self::ExecuteData, Self::RetiredAlias];
    pub const fn id(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::MalformedTable => "malformed-table",
            Self::WriteText => "write-text",
            Self::WriteRodata => "write-rodata",
            Self::ExecuteData => "execute-data",
            Self::RetiredAlias => "retired-alias",
        }
    }
    pub const fn phase(self) -> &'static str {
        match self {
            Self::Capacity | Self::MalformedTable => "pre",
            _ => "post",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageCase {
    Smp,
    SmpTopology,
    SmpRuntime,
    SmpDeadlines,
    SmpMemory,
    SmpScheduler,
    SmpPersonality,
    SmpHost,
    SmpForeign,
    SmpBrowserOwner,
    SmpHttpStress,
    SmpBrowserShared,
    Pass,
    DeliberateFail,
    ComponentFatal,
    Display,
    Gpu,
    Nvidia,
    NvidiaRetained,
    MesaNvidia,
    BrowserNvidia,
    Audio,
    Block,
    BlockReadOnly,
    Ext4Read,
    Ext4Replay,
    Ext4Namespace,
    BlockShortUsed,
    BlockBadId,
    BlockTimeout,
    BrowserAudio,
    BrowserVideo,
    BrowserDesktopMedia,
    Input,
    Threads,
    PrimaryIdle,
    Text,
    Network,
    Cxx,
    CxxExt4,
    ProfileExt4,
    GitExt4,
    Browser,
    BrowserSmp,
    BrowserExt4,
    BrowserGoogle,
    BrowserGpu,
    BrowserGpuSmp,
    BrowserScanout,
    BrowserSpeedometer,
    BrowserGoogleSmp,
    BrowserGoogleSmpSingle,
    BrowserSpeedometerSmp,
    BrowserSpeedometerSmpSingle,
    MappingBenchmark,
    MemoryCompare,
    OwnerLedger,
    Memory(MemoryCase),
    MemoryPost,
}
impl ImageCase {
    pub const ALL: [Self; 16] = [
        Self::Pass,
        Self::DeliberateFail,
        Self::ComponentFatal,
        Self::Memory(MemoryCase::Capacity),
        Self::Memory(MemoryCase::MalformedTable),
        Self::Memory(MemoryCase::WriteText),
        Self::Memory(MemoryCase::WriteRodata),
        Self::Memory(MemoryCase::ExecuteData),
        Self::Memory(MemoryCase::RetiredAlias),
        Self::Display,
        Self::Gpu,
        Self::Input,
        Self::Threads,
        Self::Text,
        Self::Network,
        Self::Cxx,
    ];
    pub fn suite() -> Vec<Self> {
        Self::ALL.into_iter().filter_map(|case| match case {
            Self::Memory(MemoryCase::WriteText) => Some(Self::MemoryPost),
            Self::Memory(MemoryCase::WriteRodata | MemoryCase::ExecuteData | MemoryCase::RetiredAlias) => None,
            other => Some(other),
        }).collect()
    }
    pub const fn id(self) -> &'static str {
        match self {
            Self::MemoryPost => "memory-post",
            Self::Smp => "smp",
            Self::SmpTopology => "smp-topology",
            Self::SmpRuntime => "smp-runtime",
            Self::SmpDeadlines => "smp-deadlines",
            Self::SmpMemory => "smp-memory",
            Self::SmpScheduler => "smp-scheduler",
            Self::SmpPersonality => "smp-personality",
            Self::SmpHost => "smp-host",
            Self::SmpForeign => "smp-foreign",
            Self::SmpBrowserOwner => "smp-browser-owner",
            Self::SmpHttpStress => "smp-http-stress",
            Self::SmpBrowserShared => "smp-browser-shared",
            Self::Pass => "pass",
            Self::DeliberateFail => "fail",
            Self::ComponentFatal => "component-fatal",
            Self::Display => "display",
            Self::Gpu => "gpu",
            Self::Nvidia => "nvidia",
            Self::NvidiaRetained => "nvidia-retained",
            Self::MesaNvidia => "mesa-nvidia",
            Self::BrowserNvidia => "browser-nvidia",
            Self::Audio => "audio",
            Self::Block => "block",
            Self::BlockReadOnly => "block-ro",
            Self::Ext4Read => "ext4-read",
            Self::Ext4Replay => "ext4-replay",
            Self::Ext4Namespace => "ext4-namespace",
            Self::BlockShortUsed => "block-short-used",
            Self::BlockBadId => "block-bad-used-id",
            Self::BlockTimeout => "block-timeout",
            Self::BrowserAudio => "browser-audio",
            Self::BrowserVideo => "browser-video",
            Self::BrowserDesktopMedia => "browser-desktop-media",
            Self::Input => "input",
            Self::Threads => "threads",
            Self::PrimaryIdle => "primary-idle",
            Self::Text => "text",
            Self::Network => "network",
            Self::Cxx => "cxx",
            Self::CxxExt4 => "cxx-ext4",
            Self::ProfileExt4 => "profile-ext4",
            Self::GitExt4 => "git-ext4",
            Self::Browser => "browser",
            Self::BrowserSmp => "browser-smp",
            Self::BrowserExt4 => "browser-ext4",
            Self::BrowserGoogle => "browser-google",
            Self::BrowserGpu => "browser-gpu",
            Self::BrowserGpuSmp => "browser-gpu-smp",
            Self::BrowserScanout => "browser-scanout",
            Self::BrowserSpeedometer => "browser-speedometer",
            Self::BrowserGoogleSmp => "browser-google-smp",
            Self::BrowserGoogleSmpSingle => "browser-google-smp-single",
            Self::BrowserSpeedometerSmp => "browser-speedometer-smp",
            Self::BrowserSpeedometerSmpSingle => "browser-speedometer-smp-single",
            Self::MappingBenchmark => "mapping-benchmark",
            Self::MemoryCompare => "memory-compare",
            Self::OwnerLedger => "owner-ledger",
            Self::Memory(case) => case.id(),
        }
    }
    pub const fn feature(self) -> Option<&'static str> {
        match self {
            Self::MemoryPost => Some("test-memory-post"),
            Self::Smp => Some("test-smp"),
            Self::SmpTopology => Some("test-smp-topology"),
            Self::SmpRuntime => Some("test-smp-runtime"),
            Self::SmpDeadlines => Some("test-smp-deadlines"),
            Self::SmpMemory => Some("test-smp-memory"),
            Self::SmpScheduler => Some("test-smp-scheduler"),
            Self::SmpPersonality => Some("test-smp-personality"),
            Self::SmpHost => Some("test-smp-host"),
            Self::SmpForeign => Some("test-smp-foreign"),
            Self::SmpBrowserOwner => Some("test-smp-browser-owner"),
            Self::SmpHttpStress => Some("test-smp-http-stress"),
            Self::SmpBrowserShared => Some("test-smp-browser-shared"),
            Self::Pass => None,
            Self::DeliberateFail => Some("test-fail"),
            Self::ComponentFatal => Some("test-component-fatal"),
            Self::Display => Some("test-display"),
            Self::Gpu => Some("test-gpu"),
            Self::Nvidia => Some("test-nvidia"),
            Self::NvidiaRetained => Some("test-nvidia-retained"),
            Self::MesaNvidia => Some("test-mesa-nvidia"),
            Self::BrowserNvidia => Some("test-browser-nvidia"),
            Self::Audio => Some("test-audio"),
            Self::Block => Some("test-block"),
            Self::BlockReadOnly => Some("test-block-ro"),
            Self::Ext4Read => Some("test-ext4-read"),
            Self::Ext4Replay => Some("test-ext4-replay"),
            Self::Ext4Namespace => Some("test-ext4-namespace"),
            Self::BlockShortUsed => Some("test-block-short-used"),
            Self::BlockBadId => Some("test-block-bad-used-id"),
            Self::BlockTimeout => Some("test-block-timeout"),
            Self::BrowserAudio => Some("test-browser-audio"),
            Self::BrowserVideo => Some("test-browser-audio-large"),
            Self::BrowserDesktopMedia => Some("test-browser-desktop-media"),
            Self::Input => Some("test-input"),
            Self::Threads => Some("test-threads"),
            Self::PrimaryIdle => Some("test-primary-idle-probe"),
            Self::Text => Some("test-text"),
            Self::Network => Some("test-network"),
            Self::Cxx => Some("test-cxx"),
            Self::CxxExt4 => Some("test-cxx-ext4"),
            Self::ProfileExt4 => Some("test-profile-ext4"),
            Self::GitExt4 => Some("test-git-ext4"),
            Self::Browser => Some("test-browser"),
            Self::BrowserSmp => Some("test-browser-smp-probe"),
            Self::BrowserExt4 => Some("test-browser-ext4"),
            Self::BrowserGoogle => Some("test-browser-google"),
            Self::BrowserGpu => Some("test-browser-gpu"),
            Self::BrowserGpuSmp => Some("test-browser-gpu-smp"),
            Self::BrowserScanout => Some("test-browser-scanout"),
            Self::BrowserSpeedometer => Some("test-browser-speedometer"),
            Self::BrowserGoogleSmp => Some("test-browser-google-smp"),
            Self::BrowserGoogleSmpSingle => Some("test-browser-google-smp-single"),
            Self::BrowserSpeedometerSmp => Some("test-browser-speedometer-smp"),
            Self::BrowserSpeedometerSmpSingle => Some("test-browser-speedometer-smp-single"),
            Self::MappingBenchmark => Some("test-mapping-benchmark"),
            Self::MemoryCompare => Some("test-memory-compare"),
            Self::OwnerLedger => Some("test-owner-ledger"),
            Self::Memory(case) => Some(match case {
                MemoryCase::Capacity => "test-memory-capacity",
                MemoryCase::MalformedTable => "test-memory-malformed-table",
                MemoryCase::WriteText => "test-memory-write-text",
                MemoryCase::WriteRodata => "test-memory-write-rodata",
                MemoryCase::ExecuteData => "test-memory-execute-data",
                MemoryCase::RetiredAlias => "test-memory-retired-alias",
            }),
        }
    }
    pub const fn is_preserved_browser(self)->bool {matches!(self,Self::Browser|Self::BrowserSmp)}
    pub const fn is_block(self)->bool {matches!(self,Self::BrowserExt4|Self::ProfileExt4|Self::CxxExt4|Self::GitExt4|Self::Ext4Namespace|Self::Ext4Replay|Self::Ext4Read|Self::Block|Self::BlockReadOnly|Self::BlockShortUsed|Self::BlockBadId|Self::BlockTimeout)}
    pub const fn block_read_only(self)->bool {self.is_block() && !matches!(self,Self::BrowserExt4|Self::ProfileExt4|Self::CxxExt4|Self::GitExt4|Self::Block|Self::Ext4Replay|Self::Ext4Namespace)}
    pub const fn block_fault(self)->Option<&'static str>{match self{Self::BlockShortUsed=>Some("short-used"),Self::BlockBadId=>Some("bad-used-id"),Self::BlockTimeout=>Some("timeout"),_=>None}}
    pub const fn uses_browser_audio(self)->bool {matches!(self,Self::BrowserAudio | Self::BrowserVideo|Self::BrowserDesktopMedia)}
    pub const fn uses_gpu(self) -> bool { matches!(self, Self::Gpu | Self::BrowserAudio | Self::BrowserVideo | Self::BrowserDesktopMedia | Self::BrowserGpu | Self::BrowserGpuSmp) }
    pub const fn is_shared_smp(self)->bool{matches!(self,Self::BrowserGoogleSmpSingle|Self::SmpBrowserShared|Self::BrowserSpeedometerSmpSingle)}
    pub const fn is_smp_browser(self)->bool{matches!(self,Self::BrowserDesktopMedia|Self::BrowserSmp|Self::BrowserGpuSmp|Self::SmpForeign|Self::SmpBrowserOwner | Self::SmpHttpStress | Self::SmpBrowserShared|Self::BrowserGoogleSmp|Self::BrowserGoogleSmpSingle|Self::BrowserSpeedometerSmp | Self::BrowserSpeedometerSmpSingle)}
    pub const fn is_speedometer(self)->bool{matches!(self,Self::BrowserSpeedometer|Self::BrowserSpeedometerSmp | Self::BrowserSpeedometerSmpSingle)}
    pub const fn is_smp(self) -> bool { matches!(self, Self::BrowserDesktopMedia | Self::BrowserSmp | Self::BrowserGpuSmp | Self::Smp | Self::SmpTopology | Self::SmpRuntime | Self::SmpDeadlines | Self::SmpMemory | Self::SmpScheduler | Self::SmpPersonality | Self::SmpHost | Self::SmpForeign | Self::SmpBrowserOwner | Self::SmpHttpStress | Self::SmpBrowserShared | Self::BrowserGoogleSmp | Self::BrowserGoogleSmpSingle | Self::BrowserSpeedometerSmp | Self::BrowserSpeedometerSmpSingle) }
    pub const fn is_runtime_benchmark(self) -> bool { matches!(self, Self::MappingBenchmark | Self::MemoryCompare | Self::OwnerLedger | Self::SmpForeign | Self::SmpBrowserOwner | Self::SmpHttpStress | Self::SmpBrowserShared) }
    pub const fn is_diagnostic_browser(self) -> bool { matches!(self, Self::BrowserNvidia | Self::BrowserAudio | Self::BrowserVideo | Self::BrowserDesktopMedia | Self::BrowserScanout | Self::BrowserGpu | Self::BrowserGpuSmp | Self::BrowserExt4 | Self::BrowserGoogle | Self::BrowserSpeedometer | Self::BrowserGoogleSmp | Self::BrowserGoogleSmpSingle | Self::BrowserSpeedometerSmp | Self::BrowserSpeedometerSmpSingle) }
    pub const fn uses_large_browser_profile(self) -> bool { self.is_diagnostic_browser() || self.is_runtime_benchmark() }
    pub const fn is_browser(self) -> bool { matches!(self, Self::BrowserNvidia | Self::BrowserAudio | Self::BrowserVideo | Self::BrowserDesktopMedia | Self::Browser | Self::BrowserSmp | Self::BrowserScanout | Self::BrowserGpu | Self::BrowserGpuSmp | Self::BrowserExt4 | Self::BrowserGoogle | Self::BrowserSpeedometer | Self::MappingBenchmark | Self::MemoryCompare | Self::OwnerLedger | Self::SmpForeign | Self::SmpBrowserOwner | Self::SmpHttpStress | Self::SmpBrowserShared | Self::BrowserGoogleSmp | Self::BrowserGoogleSmpSingle | Self::BrowserSpeedometerSmp | Self::BrowserSpeedometerSmpSingle) }
    pub const fn uses_display(self) -> bool { matches!(self, Self::MesaNvidia | Self::BrowserNvidia | Self::BrowserAudio | Self::BrowserVideo | Self::BrowserDesktopMedia | Self::Display | Self::Gpu | Self::Audio | Self::Input | Self::PrimaryIdle | Self::Threads | Self::Text | Self::Network | Self::ProfileExt4 | Self::CxxExt4 | Self::GitExt4 | Self::Cxx | Self::Browser | Self::BrowserSmp | Self::BrowserScanout | Self::BrowserGpu | Self::BrowserGpuSmp | Self::BrowserExt4 | Self::BrowserGoogle | Self::BrowserSpeedometer | Self::MappingBenchmark | Self::MemoryCompare | Self::OwnerLedger | Self::SmpForeign | Self::SmpBrowserOwner | Self::SmpHttpStress | Self::SmpBrowserShared | Self::BrowserGoogleSmp | Self::BrowserGoogleSmpSingle | Self::BrowserSpeedometerSmp | Self::BrowserSpeedometerSmpSingle) }
    pub const fn uses_network(self) -> bool { matches!(self, Self::MesaNvidia | Self::BrowserNvidia | Self::BrowserAudio | Self::BrowserVideo | Self::BrowserDesktopMedia | Self::Network | Self::ProfileExt4 | Self::CxxExt4 | Self::GitExt4 | Self::Cxx | Self::Browser | Self::BrowserSmp | Self::BrowserScanout | Self::BrowserGpu | Self::BrowserGpuSmp | Self::BrowserExt4 | Self::BrowserGoogle | Self::BrowserSpeedometer | Self::MappingBenchmark | Self::MemoryCompare | Self::OwnerLedger | Self::SmpForeign | Self::SmpBrowserOwner | Self::SmpHttpStress | Self::SmpBrowserShared | Self::BrowserGoogleSmp | Self::BrowserGoogleSmpSingle | Self::BrowserSpeedometerSmp | Self::BrowserSpeedometerSmpSingle) }
    pub const fn expected(self) -> Verdict {
        match self {
            Self::DeliberateFail | Self::ComponentFatal => Verdict::Fail,
            _ => Verdict::Pass,
        }
    }
    pub const fn requires_takeover(self) -> bool {
        !matches!(
            self,
            Self::Memory(MemoryCase::Capacity | MemoryCase::MalformedTable)
        )
    }
}

pub fn classify_memory_post(arch: Arch, serial: &str) -> Result<(), String> {
    let records: Vec<_> = serial.lines().filter(|line| line.contains("MEMORY-PROBE")).collect();
    if records.len() != 12 { return Err("post-memory suite requires four complete probes".into()); }
    for (index, case) in MemoryCase::POST.into_iter().enumerate() {
        let prefix = format!("AluminOS: MEMORY-PROBE v=1 case={} ", case.id());
        if !records[index*3..index*3+3].iter().all(|line| line.starts_with(&prefix)) {
            return Err("post-memory probe order or identity changed".into());
        }
        let isolated = serial.split_inclusive('\n').filter(|line| !line.contains("MEMORY-PROBE") || line.starts_with(&prefix)).collect::<String>();
        classify_memory_probe(arch, case, &isolated)?;
    }
    Ok(())
}

// This parser verifies serial evidence only. The caller must also require the
// existing board/process lifecycle classifier and the boot-state verifier.
pub fn classify_memory_probe(arch: Arch, case: MemoryCase, serial: &str) -> Result<(), String> {
    if !serial.ends_with('\n') || serial.contains("FAIL") || serial.contains("MEMORY ERROR") {
        return Err("truncated transcript or failure diagnostic".into());
    }
    let lines: Vec<_> = serial.lines().collect();
    let unique = |needle: &str| -> Result<usize, String> {
        let found: Vec<_> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.contains(needle))
            .collect();
        if found.len() != 1 || *found[0].1 != needle {
            return Err(format!("missing, malformed or duplicate {needle}"));
        }
        Ok(found[0].0)
    };
    let abi = unique("AluminOS: ABI stack aligned=true")?;
    if lines
        .iter()
        .filter(|line| line.contains("ABI stack aligned="))
        .count()
        != 1
    {
        return Err("conflicting ABI evidence".into());
    }
    let boot = unique("AluminOS: BOOT-STATE end support=unvalidated")?;
    let result = unique("AluminOS: TEST PASS")?;
    let records: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains("MEMORY-PROBE"))
        .collect();
    if records.len() != 3 {
        return Err("expected exactly begin, evidence, pass".into());
    }
    let prefix = format!(
        "AluminOS: MEMORY-PROBE v=1 case={} arch={} phase={} event=",
        case.id(),
        arch.name(),
        case.phase()
    );
    if *records[0].1 != format!("{prefix}begin")
        || *records[2].1 != format!("{prefix}pass")
        || boot >= records[0].0
        || abi >= records[0].0
        || records[2].0 >= result
    {
        return Err("wrong probe identity, phase or event order".into());
    }
    let evidence = records[1]
        .1
        .strip_prefix(&prefix)
        .ok_or("conflicting evidence identity")?;
    if case.phase() == "pre" {
        if lines.iter().any(|line| {
            line.contains("OWNED-MEMORY")
                || line.contains("active roots")
                || line.contains("active-roots")
                || line.contains("ACPI reread")
        }) {
            return Err("pre-activation rejection claims takeover".into());
        }
        verify_rejection(arch, case, evidence)?;
    } else {
        let proof: Vec<_> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.contains("OWNED-MEMORY"))
            .collect();
        if proof.len() != 1 {
            return Err("missing or duplicate owned-memory proof".into());
        }
        let fields = fields(
            proof[0]
                .1
                .strip_prefix("AluminOS: OWNED-MEMORY ")
                .ok_or("malformed owned-memory proof")?,
            &["roots", "tables", "leaves", "page-size"],
        )?;
        let roots = decimal(fields[0])?;
        let tables = decimal(fields[1])?;
        if roots != if arch == Arch::Aarch64 { 2 } else { 1 }
            || tables <= roots
            || tables > 512
            || decimal(fields[2])? == 0
            || fields[3] != "4096"
        {
            return Err("invalid owned-memory proof".into());
        }
        let reread = unique("AluminOS: ACPI reread checksum=ok")?;
        if lines
            .iter()
            .filter(|line| line.contains("ACPI reread"))
            .count()
            != 1
            || proof[0].0 >= reread
            || reread >= records[0].0
        {
            return Err("takeover/reread must precede post probe".into());
        }
        verify_fault(arch, case, evidence)?;
    }
    Ok(())
}

fn fields<'a>(text: &'a str, keys: &[&str]) -> Result<Vec<&'a str>, String> {
    let tokens: Vec<_> = text.split(' ').collect();
    if tokens.len() != keys.len() {
        return Err("wrong evidence field count".into());
    }
    tokens
        .iter()
        .zip(keys)
        .map(|(token, key)| {
            token
                .strip_prefix(&format!("{key}="))
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("expected field {key}"))
        })
        .collect()
}
fn hex(text: &str) -> Result<u64, String> {
    let digits = text.strip_prefix("0x").ok_or("hex requires 0x")?;
    if digits.len() != 16
        || !digits
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("hex requires sixteen lowercase digits".into());
    }
    u64::from_str_radix(digits, 16).map_err(|e| e.to_string())
}
fn decimal(text: &str) -> Result<u64, String> {
    if text.is_empty()
        || !text.bytes().all(|b| b.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return Err("noncanonical decimal".into());
    }
    text.parse::<u64>().map_err(|e| e.to_string())
}
fn verify_rejection(arch: Arch, case: MemoryCase, evidence: &str) -> Result<(), String> {
    let values = fields(
        evidence.strip_prefix("reject ").ok_or("expected reject")?,
        &[
            "stage",
            "error",
            "root0-before",
            "root1-before",
            "root0-after",
            "root1-after",
            "activation-calls",
            "injection-count",
        ],
    )?;
    let expected = match case {
        MemoryCase::Capacity => ("build", "capacity"),
        MemoryCase::MalformedTable => ("verify", "descriptor"),
        _ => return Err("wrong rejection phase".into()),
    };
    let roots = values[2..6]
        .iter()
        .map(|v| hex(v))
        .collect::<Result<Vec<_>, _>>()?;
    if (values[0], values[1]) != expected
        || roots[0] != roots[2]
        || roots[1] != roots[3]
        || (arch == Arch::X86_64 && roots[1] != 0)
        || values[6] != "0"
        || values[7] != "1"
    {
        return Err("rejection did not prove exact error and unchanged inactive roots".into());
    }
    Ok(())
}

fn verify_fault(arch: Arch, case: MemoryCase, evidence: &str) -> Result<(), String> {
    let values = fields(
        evidence.strip_prefix("fault ").ok_or("expected fault")?,
        &[
            "vector",
            "pc",
            "address",
            "status",
            "expected-pc",
            "expected-address",
            "expected-status",
            "status-mask",
            "fault-count",
            "restored",
        ],
    )?;
    let vector = decimal(values[0])?;
    let frame = values[1..8]
        .iter()
        .map(|value| hex(value))
        .collect::<Result<Vec<_>, _>>()?;
    let (pc, address, status, expected_pc, expected_address, expected_status, mask) = (
        frame[0], frame[1], frame[2], frame[3], frame[4], frame[5], frame[6],
    );
    // The guest cannot select its own acceptance mask. Only ARM data aborts
    // allow optional instruction-syndrome bits; instruction aborts check all bits.
    let (required_vector, required_status, required_mask) = match arch {
        Arch::Aarch64 => (
            512,
            match case {
                MemoryCase::WriteText | MemoryCase::WriteRodata => 0x9600004f,
                MemoryCase::ExecuteData => 0x8600000f,
                MemoryCase::RetiredAlias => 0x96000006,
                _ => return Err("wrong fault phase".into()),
            },
            if case == MemoryCase::ExecuteData {
                u64::MAX
            } else {
                0xffff_ffff_fe00_07ff
            },
        ),
        Arch::X86_64 => (
            14,
            match case {
                MemoryCase::WriteText | MemoryCase::WriteRodata => 3,
                MemoryCase::ExecuteData => 17,
                MemoryCase::RetiredAlias => 0,
                _ => return Err("wrong fault phase".into()),
            },
            u64::MAX,
        ),
    };
    // Current-EL synchronous exceptions can arrive from SP0 or SPx on ARM.
    // Lower-EL and asynchronous vector slots remain invalid for these probes.
    let vector_matches = vector == required_vector || (arch == Arch::Aarch64 && vector == 0);
    if !vector_matches
        || mask != required_mask
        || expected_status != required_status
        || status & mask != required_status
        || pc != expected_pc
        || address != expected_address
        || values[8] != "1"
        || values[9] != "1"
    {
        return Err("fault violates fixed architecture predicate, frame or restoration".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::classify_memory_post;
    use crate::{classify_memory_probe, Arch, ImageCase, MemoryCase, Verdict};

    fn prefix(arch: Arch, case: MemoryCase) -> String {
        format!(
            "AluminOS: MEMORY-PROBE v=1 case={} arch={} phase={}",
            case.id(),
            arch.name(),
            case.phase()
        )
    }
    fn pre(arch: Arch, case: MemoryCase) -> String {
        let p = prefix(arch, case);
        let (stage, error) = match case {
            MemoryCase::Capacity => ("build", "capacity"),
            MemoryCase::MalformedTable => ("verify", "descriptor"),
            _ => panic!("pre fixture only"),
        };
        format!(
            "AluminOS: BOOT-STATE end support=unvalidated\nAluminOS: ABI stack aligned=true\n{p} event=begin\n{p} event=reject stage={stage} error={error} root0-before=0x0000000000001000 root1-before=0x0000000000000000 root0-after=0x0000000000001000 root1-after=0x0000000000000000 activation-calls=0 injection-count=1\n{p} event=pass\nAluminOS: TEST PASS\n"
        )
    }
    fn rejected(arch: Arch, case: MemoryCase, serial: &str) {
        assert!(
            classify_memory_probe(arch, case, serial).is_err(),
            "accepted {serial:?}"
        );
    }
    #[test]
    fn valid_pre_cases_both_architectures() {
        for arch in [Arch::Aarch64, Arch::X86_64] {
            for case in [MemoryCase::Capacity, MemoryCase::MalformedTable] {
                let s = pre(arch, case);
                assert_eq!(classify_memory_probe(arch, case, &s), Ok(()));
                assert_eq!(
                    classify_memory_probe(arch, case, &s.replace('\n', "\r\n")),
                    Ok(())
                );
            }
        }
    }
    #[test]
    fn rejection_requires_unchanged_roots_exact_error_and_no_activation() {
        for arch in [Arch::Aarch64, Arch::X86_64] {
            for case in [MemoryCase::Capacity, MemoryCase::MalformedTable] {
                let s = pre(arch, case);
                for (from, to) in [
                    (
                        "root0-after=0x0000000000001000",
                        "root0-after=0x0000000000002000",
                    ),
                    (
                        "root1-after=0x0000000000000000",
                        "root1-after=0x0000000000001000",
                    ),
                    ("activation-calls=0", "activation-calls=1"),
                    ("injection-count=1", "injection-count=0"),
                    ("injection-count=1", "injection-count=2"),
                    ("stage=build", "stage=verify"),
                    ("stage=verify", "stage=build"),
                    ("error=capacity", "error=descriptor"),
                    ("error=descriptor", "error=capacity"),
                ] {
                    if s.contains(from) {
                        rejected(arch, case, &s.replace(from, to));
                    }
                }
                for marker in [
                    "AluminOS: OWNED-MEMORY roots=1 tables=3 leaves=9 page-size=4096",
                    "AluminOS: active roots=[1234]",
                    "AluminOS: active-roots=1234",
                    "AluminOS: ACPI reread checksum=ok",
                ] {
                    rejected(arch, case, &format!("{marker}\n{s}"));
                }
            }
        }
        let s = pre(Arch::X86_64, MemoryCase::Capacity)
            .replace(
                "root1-before=0x0000000000000000",
                "root1-before=0x0000000000001000",
            )
            .replace(
                "root1-after=0x0000000000000000",
                "root1-after=0x0000000000001000",
            );
        rejected(Arch::X86_64, MemoryCase::Capacity, &s);
    }
    #[test]
    fn strict_grammar_order_duplicates_truncation_and_failure() {
        let arch = Arch::Aarch64;
        let case = MemoryCase::Capacity;
        let s = pre(arch, case);
        for (from, to) in [
            ("v=1", "v=2"),
            ("case=capacity", "case=write-text"),
            ("arch=aarch64", "arch=x86_64"),
            ("phase=pre", "phase=post"),
            ("event=reject", "event=fault"),
            ("event=pass", "event=fail reason=setup"),
            ("event=begin", "event=unknown"),
            ("phase=pre event", "event=begin phase"),
            ("v=1 case", "v=1  case"),
            ("0x0000000000001000", "0x1000"),
            ("0x0000000000001000", "0x000000000000ABCD"),
            ("activation-calls=0", "activation-calls=00"),
            ("injection-count=1", "injection-count=+1"),
            ("event=pass\n", "event=pass extra\n"),
            ("AluminOS: MEMORY-PROBE", "prefix AluminOS: MEMORY-PROBE"),
            ("ABI stack aligned=true", "ABI stack aligned=false"),
        ] {
            rejected(arch, case, &s.replace(from, to));
        }
        for extra in [
            "FAIL",
            "AluminOS: MEMORY ERROR Capacity",
            "AluminOS: TEST FAIL",
            "AluminOS: MEMORY-PROBE nonsense",
        ] {
            rejected(arch, case, &format!("{s}{extra}\n"));
        }
        let lines: Vec<_> = s.lines().collect();
        for i in 0..lines.len() {
            let mut duplicate = lines.clone();
            duplicate.insert(i, lines[i]);
            rejected(arch, case, &(duplicate.join("\n") + "\n"));
            let mut missing = lines.clone();
            missing.remove(i);
            rejected(arch, case, &(missing.join("\n") + "\n"));
        }
        for i in 2..lines.len() - 1 {
            let mut swapped = lines.clone();
            swapped.swap(i, i + 1);
            rejected(arch, case, &(swapped.join("\n") + "\n"));
        }
        for end in 0..s.len() {
            rejected(arch, case, &s[..end]);
        }
    }
    // Independent fixture literals: ARM's architecture host tests and x86's
    // architectural supervisor #PF codes. Do not derive these from the parser.
    fn fixture_status(arch: Arch, case: MemoryCase) -> (u64, u64, u64) {
        match (arch, case) {
            (Arch::Aarch64, MemoryCase::WriteText | MemoryCase::WriteRodata) => {
                (512, 0x9600004f, 0xfffffffffe0007ff)
            }
            (Arch::Aarch64, MemoryCase::ExecuteData) => (512, 0x8600000f, u64::MAX),
            (Arch::Aarch64, MemoryCase::RetiredAlias) => (512, 0x96000006, 0xfffffffffe0007ff),
            (Arch::X86_64, MemoryCase::WriteText | MemoryCase::WriteRodata) => (14, 3, u64::MAX),
            (Arch::X86_64, MemoryCase::ExecuteData) => (14, 17, u64::MAX),
            (Arch::X86_64, MemoryCase::RetiredAlias) => (14, 0, u64::MAX),
            _ => panic!("post fixture only"),
        }
    }
    fn post(arch: Arch, case: MemoryCase) -> String {
        let p = prefix(arch, case);
        let (vector, status, mask) = fixture_status(arch, case);
        let roots = if arch == Arch::Aarch64 { 2 } else { 1 };
        format!(
            "AluminOS: BOOT-STATE end support=unvalidated\nAluminOS: ABI stack aligned=true\nAluminOS: OWNED-MEMORY roots={roots} tables=4 leaves=10 page-size=4096\nAluminOS: ACPI reread checksum=ok\n{p} event=begin\n{p} event=fault vector={vector} pc=0xffff800000001000 address=0xffff800000002000 status={status:#018x} expected-pc=0xffff800000001000 expected-address=0xffff800000002000 expected-status={status:#018x} status-mask={mask:#018x} fault-count=1 restored=1\n{p} event=pass\nAluminOS: TEST PASS\n"
        )
    }
    #[test]
    fn grouped_post_cases_require_every_fault_in_order_and_restore() {
        for arch in [Arch::Aarch64, Arch::X86_64] {
            let mut serial = post(arch, MemoryCase::WriteText).lines()
                .filter(|line| !line.contains("MEMORY-PROBE") && !line.contains("TEST PASS"))
                .map(|line| format!("{line}\n")).collect::<String>();
            for case in MemoryCase::POST {
                serial.extend(post(arch, case).lines().filter(|line| line.contains("MEMORY-PROBE")).map(|line| format!("{line}\n")));
            }
            serial.push_str("AluminOS: TEST PASS\n");
            classify_memory_post(arch, &serial).unwrap();
            for changed in [serial.replace("restored=1", "restored=0"),
                serial.replace("fault-count=1", "fault-count=2"), serial.replace("case=write-rodata", "case=write-text"),
                serial.replace("AluminOS: TEST PASS\n", ""),
                serial.lines().filter(|line| !line.contains("case=retired-alias")).map(|line|format!("{line}\n")).collect(),
                format!("{serial}AluminOS: MEMORY-PROBE unknown\n")] {
                assert!(classify_memory_post(arch, &changed).is_err());
            }
        }
    }
    #[test]
    fn normal_suite_preserves_all_case_coverage_with_fewer_boots() {
        let expected: std::collections::BTreeSet<_> = ImageCase::ALL.iter().map(|case|case.id()).collect();
        let suite = ImageCase::suite();
        assert_eq!(suite.len(), 13);
        let actual: std::collections::BTreeSet<_> = suite.into_iter().flat_map(|case|
            if case == ImageCase::MemoryPost { MemoryCase::POST.iter().map(|case|case.id()).collect::<Vec<_>>() }
            else { vec![case.id()] }).collect();
        assert_eq!(actual, expected);
    }
    #[test]
    fn valid_post_cases_both_architectures() {
        for arch in [Arch::Aarch64, Arch::X86_64] {
            for case in [
                MemoryCase::WriteText,
                MemoryCase::WriteRodata,
                MemoryCase::ExecuteData,
                MemoryCase::RetiredAlias,
            ] {
                let s = post(arch, case);
                assert_eq!(classify_memory_probe(arch, case, &s), Ok(()));
                assert_eq!(
                    classify_memory_probe(arch, case, &s.replace('\n', "\r\n")),
                    Ok(())
                );
            }
        }
    }
    #[test]
    fn arm_current_el_sp0_and_spx_are_valid_sync_vectors() {
        for case in [
            MemoryCase::WriteText,
            MemoryCase::WriteRodata,
            MemoryCase::ExecuteData,
            MemoryCase::RetiredAlias,
        ] {
            let s = post(Arch::Aarch64, case);
            assert_eq!(
                classify_memory_probe(Arch::Aarch64, case, &s.replace("vector=512", "vector=0")),
                Ok(())
            );
            rejected(Arch::Aarch64, case, &s.replace("vector=512", "vector=1024"));
        }
    }
    #[test]
    fn arm_execute_requires_full_status_mask() {
        let case = MemoryCase::ExecuteData;
        let s = post(Arch::Aarch64, case);
        assert_eq!(classify_memory_probe(Arch::Aarch64, case, &s), Ok(()));
        rejected(
            Arch::Aarch64,
            case,
            &s.replace(
                "status-mask=0xffffffffffffffff",
                "status-mask=0xfffffffffe0007ff",
            ),
        );
        rejected(
            Arch::Aarch64,
            case,
            &s.replace(" status=0x000000008600000f", " status=0x000000008600080f"),
        );
    }
    #[test]
    fn arm_optional_instruction_syndrome_does_not_choose_expected_status() {
        let case = MemoryCase::WriteText;
        let s = post(Arch::Aarch64, case);
        // ISV/SAS/SRT/etc. may describe the instruction; the fixed mask
        // deliberately excludes these fields, without trusting expected-status.
        let with_syndrome = s.replace(" status=0x000000009600004f", " status=0x0000000097fff84f");
        assert_eq!(
            classify_memory_probe(Arch::Aarch64, case, &with_syndrome),
            Ok(())
        );
        rejected(
            Arch::Aarch64,
            case,
            &s.replace(
                "expected-status=0x000000009600004f",
                "expected-status=0x000000009600000f",
            ),
        );
    }
    #[test]
    fn faults_require_fixed_arch_predicate_and_exact_frame_and_counts() {
        for arch in [Arch::Aarch64, Arch::X86_64] {
            for case in [
                MemoryCase::WriteText,
                MemoryCase::WriteRodata,
                MemoryCase::ExecuteData,
                MemoryCase::RetiredAlias,
            ] {
                let s = post(arch, case);
                for (from, to) in [
                    (" pc=0xffff800000001000", " pc=0xffff800000003000"),
                    (" address=0xffff800000002000", " address=0xffff800000004000"),
                    ("fault-count=1", "fault-count=0"),
                    ("fault-count=1", "fault-count=2"),
                    ("fault-count=1", "fault-count=01"),
                    ("restored=1", "restored=0"),
                    ("phase=post", "phase=pre"),
                    ("event=fault", "event=reject"),
                    ("checksum=ok", "checksum=bad"),
                    ("tables=4", "tables=0"),
                    ("page-size=4096", "page-size=8192"),
                ] {
                    rejected(arch, case, &s.replace(from, to));
                }
                let (vector, status, mask) = fixture_status(arch, case);
                rejected(
                    arch,
                    case,
                    &s.replace(
                        &format!("vector={vector}"),
                        if arch == Arch::Aarch64 {
                            "vector=1024"
                        } else {
                            "vector=0"
                        },
                    ),
                );
                rejected(
                    arch,
                    case,
                    &s.replace(&format!("vector={vector}"), &format!("vector=0{vector}")),
                );
                // Self-consistency is insufficient: both mask and expected bits
                // must agree with the frozen architecture contract.
                for changed_mask in [0, mask ^ 1, mask ^ (1 << 63)] {
                    rejected(
                        arch,
                        case,
                        &s.replace(
                            &format!("status-mask={mask:#018x}"),
                            &format!("status-mask={changed_mask:#018x}"),
                        ),
                    );
                }
                for bit in 0..64 {
                    if mask & (1 << bit) != 0 {
                        let wrong = status ^ (1 << bit);
                        rejected(
                            arch,
                            case,
                            &s.replace(
                                &format!("status={status:#018x}"),
                                &format!("status={wrong:#018x}"),
                            ),
                        );
                    }
                }
                for end in 0..s.len() {
                    rejected(arch, case, &s[..end]);
                }
                let evidence = s.lines().find(|line| line.contains("event=fault")).unwrap();
                let tokens: Vec<_> = evidence.split(' ').collect();
                for i in 7..tokens.len() - 1 {
                    let mut reordered = tokens.clone();
                    reordered.swap(i, i + 1);
                    rejected(arch, case, &s.replace(evidence, &reordered.join(" ")));
                }
                let lines: Vec<_> = s.lines().collect();
                for i in 0..lines.len() {
                    let mut duplicate = lines.clone();
                    duplicate.insert(i, lines[i]);
                    rejected(arch, case, &(duplicate.join("\n") + "\n"));
                    let mut missing = lines.clone();
                    missing.remove(i);
                    rejected(arch, case, &(missing.join("\n") + "\n"));
                }
                for (a, b) in [(2, 3), (3, 4), (4, 5), (5, 6), (6, 7)] {
                    let mut swapped = lines.clone();
                    swapped.swap(a, b);
                    rejected(arch, case, &(swapped.join("\n") + "\n"));
                }
                for other in [
                    MemoryCase::WriteText,
                    MemoryCase::WriteRodata,
                    MemoryCase::ExecuteData,
                    MemoryCase::RetiredAlias,
                ] {
                    if other != case {
                        rejected(arch, other, &s);
                    }
                }
                let other_arch = if arch == Arch::Aarch64 {
                    Arch::X86_64
                } else {
                    Arch::Aarch64
                };
                rejected(other_arch, case, &s);
            }
        }
    }
    #[test]
    fn immutable_cases_and_expected_verdicts() {
        let cases = ImageCase::ALL;
        assert_eq!(cases.len(), 16);
        let mut ids = std::collections::HashSet::new();
        for case in cases {
            assert!(ids.insert(case.id()));
            assert_eq!(
                case.expected(),
                if matches!(case, ImageCase::DeliberateFail | ImageCase::ComponentFatal) {
                    Verdict::Fail
                } else {
                    Verdict::Pass
                }
            );
            if let ImageCase::Memory(memory) = case {
                assert_eq!(
                    case.feature(),
                    Some(format!("test-memory-{}", memory.id()).as_str())
                );
                assert_eq!(case.requires_takeover(), memory.phase() == "post");
            }
        }
        assert_eq!(ImageCase::Pass.feature(), None);
        assert_eq!(ImageCase::DeliberateFail.feature(), Some("test-fail"));
        assert_eq!(
            ImageCase::ComponentFatal.feature(),
            Some("test-component-fatal")
        );
        assert!(ImageCase::Pass.requires_takeover());
        assert!(ImageCase::DeliberateFail.requires_takeover());
    }
}
