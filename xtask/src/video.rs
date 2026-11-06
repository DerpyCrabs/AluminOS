//! Explicit CPU presentation qualification, using the unchanged one-CPU8GiB
//! BrowserAudio hardware/feature contract and authenticated current engine.
pub const FIXTURE_SHA:&str="0e5a356f5733e44c174f48dd2cf3ef0480dd005058cdfae569841e2fdf5518b9";
pub fn validate_selection(get:impl FnMut(&str)->Option<String>)->Result<(),String>{
    validate_selection_for_arch(crate::Arch::Aarch64,get)
}
pub fn validate_selection_for_arch(arch:crate::Arch,mut get:impl FnMut(&str)->Option<String>)->Result<(),String>{
    for key in ["ALUMINOS_AUDIO_NEGATIVE","ALUMINOS_AUDIO_CONTROL_TEST","ALUMINOS_AUDIO_LIFECYCLE","ALUMINOS_AUDIO_TEARDOWN",
        "ALUMINOS_AUDIO_CODEC","ALUMINOS_DERP_ORIGIN","ALUMINOS_DERP_ROOT","ALUMINOS_SHELL","ALUMINOS_SHELL_INPUT",
        "ALUMINOS_INPUT_LATENCY","ALUMINOS_PAGE_LOAD","ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS","ALUMINOS_NATIVE_IDLE_POLICY"] {
        if get(key).is_some(){return Err(format!("browser-video excludes override {key}"));}
    }
    if get("ALUMINOS_AUDIO_BROWSER_MEMORY").is_some_and(|value|value!="8192"){
        return Err("browser-video has a fixed8GiB contract".into());
    }
    crate::desktop_media::validate_engine_selection(&mut get)?;
    crate::desktop_media::validate_audio_selection_for_arch(&get("ALUMINOS_AUDIO_PLATFORM").ok_or("browser-video requires normal audio")?,arch)?;
    Ok(())
}
