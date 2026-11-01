//! Separate x86 CPU presentation selection; original archive pins stay intact.
use std::path::PathBuf;
pub const CPU_PRESENTATION_CANDIDATE: &str = "cpuvideo-x86-02@3af58c3580281c193fd8ec82c014fc0d55ba4da42ea7b8c9b3028588e5f84022";
pub const CANDIDATE: &str = "native-capacity-x86-02@825f8ca0b46eabaf84f088564397a98c2cf04f16c7c7c403b532594672c9dabe";
pub const HANDOFF_CANDIDATE: &str = "presentationhandoff-x86-01@2e4d7def9ae98fc917ede672a3f130f46fa66d6f25bfbe41859c26237783bab9";
pub const CONTEXT_CANDIDATE: &str = "contextinitialized-x86-01@0008671792d128dc250a78d40fa38cbbcc079b364f1abb71937c41ec095a5ae4";
pub const BROWSER_CLOSE_CANDIDATE: &str = "browser-close-x86-01@f106cbafdcef5a5d8952de74ce62d39978ccd96c7dd92efb8606c15ba959dfde";
pub const IMAGE_REQUEST_CANDIDATE: &str = "image-ownership-x86-01@e8fa42824c18a82cf7951032743dba4392bb9ceba425a4477995c7b63a910416";
pub fn freezer(selection:&str)->Result<&'static str,String> {
    match selection {
        CANDIDATE=>Ok("toolchains/cxx/native-capacity/package.py"),
        CPU_PRESENTATION_CANDIDATE=>Ok("toolchains/cxx/cpu-video/x86_candidate.py"),
        HANDOFF_CANDIDATE=>Ok("toolchains/cxx/x86-presentation/package.py"),
        CONTEXT_CANDIDATE=>Ok("toolchains/cxx/x86-context/package.py"),
        BROWSER_CLOSE_CANDIDATE=>Ok("toolchains/cxx/x86-browser-close/inputs.py"),
        IMAGE_REQUEST_CANDIDATE=>Ok("toolchains/cxx/x86-browser-close/inputs.py"),
        _=>Err("unrecognized x86 candidate".into()),
    }
}
pub const ORIGINAL: &str = "system-input-02";
pub fn select(allowed: bool, has_original_overrides: bool, value: Option<String>, store: Option<PathBuf>) -> Result<Option<(String,PathBuf)>,String> {
    let Some(value)=value else {
        if store.is_some(){return Err("x86 trial store requires explicit candidate".into());}
        return Ok(None);
    };
    if !allowed{return Err("x86 candidate requires explicit x86 browser build/run/test".into());}
    if value==ORIGINAL {
        if store.is_some(){return Err("original x86 closure does not use a trial store".into());}
        return Ok(None);
    }
    if freezer(&value).is_err() || has_original_overrides{return Err("exact x86 candidate required; original input overrides cannot be ignored".into());}
    let store=store.ok_or("x86 candidate requires ALUMINOS_X86_TRIAL_STORE")?;
    if !store.is_absolute() || !store.is_dir() || !store.canonicalize().is_ok_and(|path|path==store){return Err("x86 trial store must be a real canonical absolute directory".into());}
    Ok(Some((value,store)))
}
