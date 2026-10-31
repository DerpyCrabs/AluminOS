//! Explicit combined ARM desktop/media profile. This selects host inputs and
//! closed hardware; it grants no native device or application capability.
use std::path::PathBuf;
pub const ORIGIN:&str="http://127.0.0.1:31983";
pub const URL:&str="https://aluminos.test/desktop";
pub const AUDIO_SHA:&str="a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113";
pub const CANDIDATE:&str="osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c";
/// Explicit diagnostic kernel only. Hardware, C++ object and closure stay pinned.
pub fn idle_feature(arch:crate::Arch,case:crate::ImageCase,value:Option<&str>)->Result<Option<&'static str>,String>{
    match value {
        None|Some("0")=>Ok(None),
        Some("1") if arch==crate::Arch::Aarch64 && case==crate::ImageCase::BrowserDesktopMedia=>Ok(Some("test-browser-idle-counters")),
        _=>Err("idle counters require explicit ARM browser-desktop-media and selector 0 or 1".into()),
    }
}
pub fn validate_origin(value:&str)->Result<(),String>{
    if value==ORIGIN || value==format!("{ORIGIN}/") {Ok(())}else{Err("desktop media requires explicit http://127.0.0.1:31983 origin".into())}
}
pub fn validate_audio_selection(value:&str)->Result<(),String>{
    let (path,sha)=value.rsplit_once('@').ok_or("normal v6 audio path@sha256 required")?;
    if sha!=AUDIO_SHA || !std::path::Path::new(path).is_absolute(){return Err("desktop media requires the exact normal v6 audio object".into());}
    Ok(())
}
#[derive(Debug)]
pub struct Selection {pub origin:String,pub audio:String,pub commands:PathBuf,pub assets:PathBuf}
impl Selection {
    pub fn from_env()->Result<Self,String>{Self::from_lookup(|key|std::env::var(key).ok())}
    pub fn from_lookup(mut get:impl FnMut(&str)->Option<String>)->Result<Self,String>{
        for key in ["ALUMINOS_AUDIO_CONTROL_TEST","ALUMINOS_AUDIO_NEGATIVE","ALUMINOS_AUDIO_LIFECYCLE","ALUMINOS_AUDIO_TEARDOWN","ALUMINOS_DERP_ROOT","ALUMINOS_INPUT_LATENCY","ALUMINOS_PAGE_LOAD","ALUMINOS_DEADLINE_TRACE"] {
            if get(key).as_deref()==Some("1"){return Err(format!("desktop media excludes diagnostic override {key}"));}
        }
        if get("ALUMINOS_AUDIO_BROWSER_MEMORY").is_some_and(|v|v!="8192"){return Err("desktop media has a fixed8GiB contract".into());}
        let mut required=|key:&str|get(key).filter(|v|!v.is_empty()).ok_or_else(||format!("desktop media requires explicit {key}"));
        let origin=required("ALUMINOS_DERP_ORIGIN")?;validate_origin(&origin)?;
        let audio=required("ALUMINOS_AUDIO_PLATFORM")?;validate_audio_selection(&audio)?;
        if required("ALUMINOS_ARM_BROWSER_CANDIDATE")?!=CANDIDATE{return Err("desktop media requires the unchanged accepted ARM closure candidate".into());}
        let store=PathBuf::from(required("ALUMINOS_ARM_TRIAL_STORE")?);
        let commands=PathBuf::from(required("ALUMINOS_SHELL_COMPILE_COMMANDS")?);
        let assets=PathBuf::from(required("ALUMINOS_SHELL_ASSETS")?);
        if [&store,&commands,&assets].iter().any(|p|!p.is_absolute()){return Err("desktop media input paths must be absolute".into());}
        Ok(Self{origin:ORIGIN.into(),audio,commands,assets})
    }
}
