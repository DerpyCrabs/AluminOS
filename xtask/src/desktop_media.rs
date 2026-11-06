//! Explicit combined desktop/media profile. This selects current host inputs and
//! closed hardware; it grants no native device or application capability.
use std::path::PathBuf;
pub const ORIGIN:&str="http://127.0.0.1:31983";
pub const URL:&str="https://aluminos.test/desktop";
pub const AUDIO_SHA:&str="a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113";
pub const X86_AUDIO_SHA:&str="e2b68f5f4966a37abdf1f6c199f89dda03168123cc6cfd09ca645f0c4de3ff33";
/// Validate selection syntax here; current/freeze.py authenticates all bytes before build.
pub fn validate_engine_selection(mut get:impl FnMut(&str)->Option<String>)->Result<(),String>{
    for key in ["ALUMINOS_ARM_BROWSER_CANDIDATE","ALUMINOS_X86_BROWSER_CANDIDATE","ALUMINOS_ARM_TRIAL_STORE","ALUMINOS_X86_TRIAL_STORE"] {
        if get(key).is_some(){return Err(format!("retired browser selector {key}; use ALUMINOS_CURRENT_ENGINE"));}
    }
    let value=get("ALUMINOS_CURRENT_ENGINE").ok_or("current engine manifest required")?;
    let (path,digest)=value.rsplit_once('@').ok_or("current engine requires manifest@sha256")?;
    if !std::path::Path::new(path).is_absolute() || digest.len()!=64 || !digest.bytes().all(|b|b.is_ascii_hexdigit()) {
        return Err("current engine requires absolute manifest@sha256".into());
    }
    Ok(())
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
        validate_engine_selection(&mut get)?;
        let mut required=|key:&str|get(key).filter(|v|!v.is_empty()).ok_or_else(||format!("desktop media requires explicit {key}"));
        let origin=required("ALUMINOS_DERP_ORIGIN")?;validate_origin(&origin)?;
        let audio=required("ALUMINOS_AUDIO_PLATFORM")?;validate_audio_selection_for_arch(&audio,arch)?;
        let commands=PathBuf::from(required("ALUMINOS_SHELL_COMPILE_COMMANDS")?);
        let assets=PathBuf::from(required("ALUMINOS_SHELL_ASSETS")?);
        if [&commands,&assets].iter().any(|p|!p.is_absolute()){return Err("desktop media input paths must be absolute".into());}
        Ok(Self{origin:ORIGIN.into(),audio,commands,assets})
    }
}
