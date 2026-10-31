// Minimal dependencies for the actual extracted State methods. The Desktop
// and window Registry are real. The unused scanout branch is unsupported here.
mod native_surfaces {
    pub struct Registry<W>(core::marker::PhantomData<W>);
    impl<W:Copy+Eq> Registry<W>{
        pub fn new()->Self{Self(core::marker::PhantomData)}
        pub fn image(&self,_view:u64,_address:usize)->Result<aluminos_scene::Image,()>{Err(())}
    }
}
mod browser_input {
    #[derive(Debug)]
    pub enum Command {Resize{width:u32,height:u32}}
}
struct Info(u32,u32);
impl Info{fn width(&self)->u32{self.0}fn height(&self)->u32{self.1}}
struct AttachmentState<'a>{
    desktop:&'a mut Desktop,window:aluminos_desktop::WindowId,view_id:u64,shell_view:Option<u64>,stopped:bool,
    scanout:Option<aluminos_scene::Image>,scanout_source:Option<(usize,Rect)>,shell_revision:u64,
    local:Option<aluminos_derp_desktop::web_route::Route<aluminos_filesystem::resource::ResourceVolume>>,
}
impl AttachmentState<'_>{fn output_info(&self)->Info{let(w,h)=OUTPUT.with(Cell::get);Info(w,h)}}
include!(concat!(env!("OUT_DIR"),"/production_shell_attachment.rs"));
