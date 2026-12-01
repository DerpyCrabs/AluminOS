use std::{ffi::c_void,marker::PhantomData,ptr::NonNull};
struct SceneRenderer<'a>{native:NonNull<c_void>,_owner:PhantomData<&'a mut ()>}
/* DESTROY_DECLARATION */
mod application_runtime {
    pub fn fatal(reason:&str)->! {
        assert_eq!(reason,"gpu-scene-retirement-failed");
        std::process::exit(17)
    }
}
/* PRODUCTION_DROP */
fn main(){
    let renderer=SceneRenderer{native:NonNull::dangling(),_owner:PhantomData};
    drop(renderer);
    // A failed destructor must not return the borrow to its caller.
    if std::env::var_os("ALUMINOS_SCENE_DESTROY_FAILURE").is_some(){std::process::exit(99);}
}
