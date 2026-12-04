//! Existing diagnostic profiles opt into verbose event/measurement records.
//! Ordinary local desktop input and presentation avoid console formatting/I/O.
#![forbid(unsafe_code)]

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum BrowserProfile { Normal, DerpBirdEngine, LocalDesktop, ShellInput, InputLatency, PageLoad, IdleCounters, WorkerPanic, AudioControls, Speedometer, DeadlineTrace, SmpOwner, HttpStress }
static PROFILE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(BrowserProfile::Normal as u8);

impl BrowserProfile {
    pub(crate) fn owner_probe() -> bool { Self::SmpOwner.selected() || Self::HttpStress.selected() }
    pub(crate) fn speedometer() -> bool { Self::Speedometer.selected() || Self::DeadlineTrace.selected() }
    pub(crate) fn selected(self) -> bool {
        PROFILE.load(core::sync::atomic::Ordering::Relaxed) == self as u8
    }
}
pub(crate) fn verbose_diagnostics() -> bool {
    !BrowserProfile::LocalDesktop.selected()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockMode { ReadWrite, ReadOnly, Fault(BlockFault) }
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockFault { ShortUsed, BadId, Timeout }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Program { Sqlite, Profile, Git }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Diagnostic { PrimaryIdle {legacy:bool,activity:bool}, Program(Program), Browser(BrowserProfile), Ext4Read, Ext4Replay, Ext4Namespace, SmpForeign, SmpMemory, SmpPersonality, SmpScheduler, SmpTopology, SmpDeadlines, SmpRuntime, SmpHost, NvidiaInventory, NvidiaRetained, NvidiaCompute, MesaCompiler, MesaNvidia, SkiaNvidia, Block(BlockMode), MemoryPre(crate::memory_probe::PreCase), MemoryPost(Option<crate::memory_probe::PostCase>), None, Bootstrap, Threads, Audio, Display, Gpu, Input, Text, Network, DeliberateFail, ComponentFatal, ComponentRestart, OwnerLedger, MemoryCompare, MappingBenchmark, CompareScanout }
impl Diagnostic {
    pub(crate) fn activate_browser_profile(self) {
        let profile = match self { Self::Browser(profile) => profile, _ => BrowserProfile::Normal };
        PROFILE.store(profile as u8, core::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn post_probes(&self) -> &[crate::memory_probe::PostCase] {
        use crate::memory_probe::PostCase::*;
        match self {
            Self::MemoryPost(None) => &[WriteText, WriteRodata, ExecuteData, RetiredAlias],
            Self::MemoryPost(Some(case)) => core::slice::from_ref(case),
            _ => &[],
        }
    }
    pub(crate) fn parse(module: Option<&[u8]>) -> Option<Self> {
        use crate::memory_probe::{PostCase, PreCase};
        match module {
            Some(b"cxx-ext4\n") => Some(Self::Program(Program::Sqlite)),
            Some(b"profile-ext4\n") => Some(Self::Program(Program::Profile)),
            Some(b"git-ext4\n") => Some(Self::Program(Program::Git)),
            Some(b"primary-idle\n") => Some(Self::PrimaryIdle {legacy:false,activity:false}),
            Some(b"primary-idle-activity\n") => Some(Self::PrimaryIdle {legacy:false,activity:true}),
            Some(b"primary-idle-legacy\n") => Some(Self::PrimaryIdle {legacy:true,activity:false}),
            Some(b"ext4-namespace\n") => Some(Self::Ext4Namespace),
            Some(b"ext4-read\n") => Some(Self::Ext4Read),
            Some(b"ext4-replay\n") => Some(Self::Ext4Replay),
            Some(b"local-desktop\n") => Some(Self::Browser(BrowserProfile::LocalDesktop)),
            Some(b"derpbird-engine\n") => Some(Self::Browser(BrowserProfile::DerpBirdEngine)),
            Some(b"shell-input\n") => Some(Self::Browser(BrowserProfile::ShellInput)),
            Some(b"input-latency\n") => Some(Self::Browser(BrowserProfile::InputLatency)),
            Some(b"speedometer\n") => Some(Self::Browser(BrowserProfile::Speedometer)),
            Some(b"deadline-trace\n") => Some(Self::Browser(BrowserProfile::DeadlineTrace)),
            Some(b"audio-controls\n") => Some(Self::Browser(BrowserProfile::AudioControls)),
            Some(b"browser-audio\n" | b"desktop-media\n") => Some(Self::Browser(BrowserProfile::Normal)),
            Some(b"worker-panic\n") => Some(Self::Browser(BrowserProfile::WorkerPanic)),
            Some(b"idle-counters\n") => Some(Self::Browser(BrowserProfile::IdleCounters)),
            Some(b"page-load\n") => Some(Self::Browser(BrowserProfile::PageLoad)),
            Some(b"smp\n" | b"smp-topology\n") => Some(Self::SmpTopology),
            Some(b"smp-browser-owner\n") => Some(Self::Browser(BrowserProfile::SmpOwner)),
            Some(b"smp-http-stress\n") => Some(Self::Browser(BrowserProfile::HttpStress)),
            Some(b"smp-memory\n") => Some(Self::SmpMemory),
            Some(b"smp-foreign\n") => Some(Self::SmpForeign),
            Some(b"smp-personality\n") => Some(Self::SmpPersonality),
            Some(b"smp-scheduler\n") => Some(Self::SmpScheduler),
            Some(b"smp-deadlines\n") => Some(Self::SmpDeadlines),
            Some(b"smp-runtime\n") => Some(Self::SmpRuntime),
            Some(b"smp-host\n") => Some(Self::SmpHost),
            Some(b"nvidia-compute\n") => Some(Self::NvidiaCompute),
            Some(b"mesa-compiler\n") => Some(Self::MesaCompiler),
            Some(b"mesa-nvidia\n") => Some(Self::MesaNvidia),
            Some(b"skia-nvidia\n") => Some(Self::SkiaNvidia),
            Some(b"nvidia-inventory\n") => Some(Self::NvidiaInventory),
            Some(b"nvidia-retained\n") => Some(Self::NvidiaRetained),
            Some(b"block\n") => Some(Self::Block(BlockMode::ReadWrite)),
            Some(b"block-ro\n") => Some(Self::Block(BlockMode::ReadOnly)),
            Some(b"block-short-used\n") => Some(Self::Block(BlockMode::Fault(BlockFault::ShortUsed))),
            Some(b"block-bad-used-id\n") => Some(Self::Block(BlockMode::Fault(BlockFault::BadId))),
            Some(b"block-timeout\n") => Some(Self::Block(BlockMode::Fault(BlockFault::Timeout))),
            Some(b"capacity\n") => Some(Self::MemoryPre(PreCase::Capacity)),
            Some(b"malformed-table\n") => Some(Self::MemoryPre(PreCase::MalformedTable)),
            Some(b"memory-post\n") => Some(Self::MemoryPost(None)),
            Some(b"write-text\n") => Some(Self::MemoryPost(Some(PostCase::WriteText))),
            Some(b"write-rodata\n") => Some(Self::MemoryPost(Some(PostCase::WriteRodata))),
            Some(b"execute-data\n") => Some(Self::MemoryPost(Some(PostCase::ExecuteData))),
            Some(b"retired-alias\n") => Some(Self::MemoryPost(Some(PostCase::RetiredAlias))),
            None => Some(Self::None),
            Some(b"audio\n") => Some(Self::Audio),
            Some(b"gpu\n") => Some(Self::Gpu),
            Some(b"display\n") => Some(Self::Display),
            Some(b"threads\n") => Some(Self::Threads),
            Some(b"input\n") => Some(Self::Input),
            Some(b"text\n") => Some(Self::Text),
            Some(b"network\n") => Some(Self::Network),
            Some(b"pass\n") => Some(Self::Bootstrap),
            Some(b"fail\n") => Some(Self::DeliberateFail),
            Some(b"component-fatal\n") => Some(Self::ComponentFatal),
            Some(b"component-restart\n") => Some(Self::ComponentRestart),
            Some(b"owner-ledger\n") => Some(Self::OwnerLedger),
            Some(b"compare-scanout\n") => Some(Self::CompareScanout),
            Some(b"memory-compare\n") => Some(Self::MemoryCompare),
            Some(b"mapping-benchmark\n") => Some(Self::MappingBenchmark),
            _ => None,
        }
    }
}

static MEASURING_MEMORY:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
pub(crate) fn set_measuring_memory(active:bool) {
    MEASURING_MEMORY.store(active,core::sync::atomic::Ordering::Relaxed);
}
pub(crate) fn measuring_memory()->bool {
    MEASURING_MEMORY.load(core::sync::atomic::Ordering::Relaxed)
}

static COMPARE_SCANOUT:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
pub(crate) fn enable_scanout_verification() {
    COMPARE_SCANOUT.store(true,core::sync::atomic::Ordering::Release);
}
pub(crate) fn scanout_verification_requested()->bool {
    COMPARE_SCANOUT.load(core::sync::atomic::Ordering::Acquire)
}

static BOOT_DIAGNOSTIC: spin::Once<Diagnostic> = spin::Once::new();
pub(crate) fn select_boot_diagnostic(diagnostic: Diagnostic) {
    BOOT_DIAGNOSTIC.call_once(|| diagnostic);
}
pub(crate) fn selected() -> Diagnostic {
    BOOT_DIAGNOSTIC.get().copied().unwrap_or(Diagnostic::None)
}
pub(crate) fn qualify_cpu_irqs() -> bool {
    BrowserProfile::owner_probe() || BrowserProfile::WorkerPanic.selected() || matches!(selected(), Diagnostic::SmpMemory | Diagnostic::SmpTopology | Diagnostic::SmpScheduler | Diagnostic::SmpPersonality | Diagnostic::SmpHost
        | Diagnostic::SmpRuntime | Diagnostic::SmpDeadlines | Diagnostic::SmpForeign)
}
