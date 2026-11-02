//! Explicit combined ARM desktop/media profile. This selects host inputs and
//! closed hardware; it grants no native device or application capability.
use std::path::PathBuf;
pub const ORIGIN:&str="http://127.0.0.1:31983";
pub const URL:&str="https://aluminos.test/desktop";
pub const AUDIO_SHA:&str="a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113";
pub const X86_AUDIO_SHA:&str="e2b68f5f4966a37abdf1f6c199f89dda03168123cc6cfd09ca645f0c4de3ff33";
pub const CANDIDATE:&str="osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c";
pub const RESERVE_COMMIT_CANDIDATE:&str="osreservecommit-perf01@a809f323dfa9ec3a79dd6a3ef5804e287674cc5a90fc76a118e6bb4762addc42";
pub const MEMORY_RUNTIME_CANDIDATE:&str="contextinitialized-runtime01@cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411";
pub const MEMORY_RESERVE_CANDIDATE:&str="contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d";
pub const IDLE_RETIREMENT_CANDIDATE:&str="idle-retirement099-draft01@9671dfa1e2ff070f66ec3b0950ad9e519bdcc206639c6a277117bdc256302384";
pub const DOCUMENT_JOIN_CANDIDATE:&str="document-join9671-draft01@745cf09858e838b50cc3e06350f5aa2c0b9113a97f24d099e8c6d09df37bde37";
pub const PARSER_ABORT_CANDIDATE:&str="parser-abort745-draft01@0cdfaa87f122bd8c38582b778b7f95bd5af1885ed3ae5fc13ae374151d84179f";
pub const GC_ENUMERATION_CANDIDATE:&str="gc-enumeration0cdf-draft01@238df6324a417e6950f72108a9de1287bb55ac231a6c6a2d236c1a668de4b0ad";
pub fn validate_arm_candidate(value:&str)->Result<(),String> {
    if [CANDIDATE,RESERVE_COMMIT_CANDIDATE,MEMORY_RUNTIME_CANDIDATE,MEMORY_RESERVE_CANDIDATE,IDLE_RETIREMENT_CANDIDATE,DOCUMENT_JOIN_CANDIDATE,PARSER_ABORT_CANDIDATE,GC_ENUMERATION_CANDIDATE].contains(&value) {Ok(())}
    else {Err("desktop media requires an exact explicitly admitted ARM closure candidate".into())}
}
/// Explicit diagnostic kernel only. Hardware, C++ object and closure stay pinned.
pub fn idle_feature(arch:crate::Arch,case:crate::ImageCase,value:Option<&str>)->Result<Option<&'static str>,String>{
    match value {
        None|Some("0")=>Ok(None),
        Some("1") if arch==crate::Arch::Aarch64 && case==crate::ImageCase::BrowserDesktopMedia=>Ok(Some("test-browser-idle-counters")),
        _=>Err("idle counters require explicit ARM browser-desktop-media and selector 0 or 1".into()),
    }
}
/// Focused non-SMP ARM GPU images use the bounded activity policy.
/// The ordinary desktop always uses the common SMP idle scheduler.
/// An explicit legacy selection retains the polling control for comparisons.
pub fn idle_policy_feature(arch:crate::Arch,case:crate::ImageCase,value:Option<&str>,_latency:bool)->Result<Option<&'static str>,String>{
    use crate::{Arch,ImageCase};
    if case==ImageCase::BrowserDesktopMedia {
        return match value {None|Some("legacy")=>Ok(None),_=>Err("desktop uses the common SMP idle scheduler".into())};
    }
    match value {
        Some("legacy") if arch==Arch::Aarch64 && case==ImageCase::PrimaryIdle=>Ok(Some("test-primary-idle-probe-legacy")),
        None if arch==Arch::Aarch64 && case==ImageCase::BrowserGpu=>Ok(Some("native-primary-idle-activity")),
        None|Some("legacy")=>Ok(None),
        Some("deadline") if arch==Arch::Aarch64 && case==ImageCase::PrimaryIdle=>Ok(None),
        Some("deadline") if arch==Arch::Aarch64 && case==ImageCase::BrowserGpu=>Ok(Some("native-primary-idle")),
        Some("deadline-activity") if arch==Arch::Aarch64 && case==ImageCase::BrowserGpu=>Ok(Some("native-primary-idle-activity")),
        _=>Err("native idle policy requires ARM: legacy/deadline for GPU or native-probe; deadline-activity for GPU".into()),
    }
}
pub fn validate_origin(value:&str)->Result<(),String>{
    if value==ORIGIN || value==format!("{ORIGIN}/") {Ok(())}else{Err("desktop media requires explicit http://127.0.0.1:31983 origin".into())}
}
pub fn validate_audio_selection(value:&str)->Result<(),String>{
    validate_audio_selection_for_arch(value,crate::Arch::Aarch64)
}
pub fn validate_audio_selection_for_arch(value:&str,arch:crate::Arch)->Result<(),String>{
    let (path,sha)=value.rsplit_once('@').ok_or("normal v6 audio path@sha256 required")?;
    let expected=match arch {crate::Arch::Aarch64=>AUDIO_SHA,crate::Arch::X86_64=>X86_AUDIO_SHA};
    if sha!=expected || !std::path::Path::new(path).is_absolute(){return Err("desktop media requires the exact target's normal audio object".into());}
    Ok(())
}
#[derive(Debug)]
pub struct Selection {pub origin:String,pub audio:String,pub commands:PathBuf,pub assets:PathBuf}
impl Selection {
    pub fn from_env()->Result<Self,String>{Self::from_env_for_arch(crate::Arch::Aarch64)}
    pub fn from_env_for_arch(arch:crate::Arch)->Result<Self,String>{Self::from_lookup_for_arch(arch,|key|std::env::var(key).ok())}
    pub fn from_lookup(get:impl FnMut(&str)->Option<String>)->Result<Self,String>{Self::from_lookup_for_arch(crate::Arch::Aarch64,get)}
    pub fn from_lookup_for_arch(arch:crate::Arch,mut get:impl FnMut(&str)->Option<String>)->Result<Self,String>{
        for key in ["ALUMINOS_AUDIO_CONTROL_TEST","ALUMINOS_AUDIO_NEGATIVE","ALUMINOS_AUDIO_LIFECYCLE","ALUMINOS_AUDIO_TEARDOWN","ALUMINOS_DERP_ROOT","ALUMINOS_INPUT_LATENCY","ALUMINOS_PAGE_LOAD","ALUMINOS_DEADLINE_TRACE"] {
            if get(key).as_deref()==Some("1"){return Err(format!("desktop media excludes diagnostic override {key}"));}
        }
        if get("ALUMINOS_AUDIO_BROWSER_MEMORY").is_some_and(|v|v!="8192"){return Err("desktop media has a fixed8GiB contract".into());}
        let mut required=|key:&str|get(key).filter(|v|!v.is_empty()).ok_or_else(||format!("desktop media requires explicit {key}"));
        let origin=required("ALUMINOS_DERP_ORIGIN")?;validate_origin(&origin)?;
        let audio=required("ALUMINOS_AUDIO_PLATFORM")?;validate_audio_selection_for_arch(&audio,arch)?;
        let store=match arch {
            crate::Arch::Aarch64=>{
                validate_arm_candidate(&required("ALUMINOS_ARM_BROWSER_CANDIDATE")?)?;
                PathBuf::from(required("ALUMINOS_ARM_TRIAL_STORE")?)
            },
            crate::Arch::X86_64=>{
                if ![crate::x86_candidate::CANDIDATE,crate::x86_candidate::BROWSER_CLOSE_CANDIDATE,crate::x86_candidate::IMAGE_REQUEST_CANDIDATE].contains(&required("ALUMINOS_X86_BROWSER_CANDIDATE")?.as_str()){return Err("desktop media requires an exact x86 desktop candidate".into());}
                PathBuf::from(required("ALUMINOS_X86_TRIAL_STORE")?)
            },
        };
        let commands=PathBuf::from(required("ALUMINOS_SHELL_COMPILE_COMMANDS")?);
        let assets=PathBuf::from(required("ALUMINOS_SHELL_ASSETS")?);
        if [&store,&commands,&assets].iter().any(|p|!p.is_absolute()){return Err("desktop media input paths must be absolute".into());}
        Ok(Self{origin:ORIGIN.into(),audio,commands,assets})
    }
}
