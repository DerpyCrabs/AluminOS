//! Intel compositor task's ownership of browser and shell image publications.
use alloc::{collections::BTreeMap,vec::Vec};
use aluminos_scene::{composition::DrawId, ImagePublication};
use core::{ffi::c_void,ptr::NonNull};
use aluminos_scene::{GpuImage,GpuImageDomain,GpuImageRetirement,PixelFormat};

unsafe extern "C" {
    fn aluminos_anv_session_draw(session:*mut c_void,draws:*mut DesktopDraw,count:u32,slot:u32,output:*mut *const u8,bytes:usize)->i32;
    fn aluminos_anv_desktop_texture_release(session:*mut c_void,texture:*mut c_void);
    fn aluminos_anv_session_import(session:*mut c_void,image:*const crate::mesa_gpu::PublishedGpuImage,out:*mut *mut c_void)->i32;
    fn aluminos_anv_session_release(session:*mut c_void,publication:*mut c_void)->i32;
}
#[repr(C)]
struct DesktopDraw {
    x:u32, y:u32, width:u32, height:u32, source_x:u32, source_y:u32, source_width:u32, source_height:u32,
    color:[f32;4], pixels:*const u8, bytes:usize, stride:usize, format:u32, publication:*mut c_void, texture:*mut c_void,
}

pub(crate) struct Renderer {
    session:*mut c_void,
    completed:Option<(NonNull<u8>,usize)>,
    domain:GpuImageDomain,
    textures:BTreeMap<DrawId,(ImagePublication,NonNull<c_void>)>,
    publications:BTreeMap<u64,(NonNull<c_void>,GpuImageRetirement)>,
}
impl Renderer {
    /// The owning compositor task keeps session and its device alive until all
    /// scene publications have been released and this renderer is dropped.
    pub(crate) unsafe fn new(session:*mut c_void)->Self {
        Self {session,completed:None,domain:Default::default(),textures:BTreeMap::new(),publications:BTreeMap::new()}
    }

    pub(crate) unsafe fn import(&mut self, image:&crate::mesa_gpu::PublishedGpuImage)->Result<GpuImage,i32> {
        let format=match image.format {
            37=>PixelFormat::Rgba8Premultiplied,44=>PixelFormat::Bgra8Premultiplied,_=>return Err(-11),
        };
        let (published,retirement)=self.domain.publish(image.width,image.height,format).map_err(|_|-1)?;
        let mut native=core::ptr::null_mut();
        let status=unsafe {aluminos_anv_session_import(self.session,image,&mut native)};
        if status!=0 {return Err(status);}
        self.publications.insert(published.serial(),(NonNull::new(native).expect("ANV publication"),retirement));
        Ok(published)
    }

    pub(crate) fn release_all(&mut self)->Result<(),i32> {
        for (_,(_,texture)) in core::mem::take(&mut self.textures) {
            unsafe {aluminos_anv_desktop_texture_release(self.session,texture.as_ptr())};
        }
        while let Some((&key,(native,_)))=self.publications.first_key_value() {
            let status=unsafe {aluminos_anv_session_release(self.session,native.as_ptr())};
            if status!=0 {return Err(status);}
            self.publications.remove(&key);
        }
        Ok(())
    }

    pub(crate) fn collect(&mut self)->Result<(),i32> {
        let retired:Vec<_>=self.publications.iter().filter_map(|(key,(_,lease))|lease.retired().then_some(*key)).collect();
        for key in retired {
            let status=unsafe {aluminos_anv_session_release(self.session,self.publications[&key].0.as_ptr())};
            if status!=0 {return Err(status);}
            self.publications.remove(&key);
        }
        Ok(())
    }

    pub(crate) fn pixels(&self)->&[u8] {
        // The session owns this coherent mapping. Only the next exclusive
        // render can submit another write, and it waits for the copy fence.
        self.completed.map_or(&[], |(ptr,len)|unsafe {core::slice::from_raw_parts(ptr.as_ptr(),len)})
    }

    pub(crate) fn render(&mut self, scene:&aluminos_scene::composition::Composition, slot:u32, bytes:usize)->i32 {
    self.completed=None;
    use aluminos_scene::{composition::Source,PixelFormat};
    if let Err(status)=self.collect() {return status;}
    let mut draws=Vec::with_capacity(scene.draws().len());
    for draw in scene.draws() {
        let r=draw.destination;
        let mut d=DesktopDraw{x:r.x,y:r.y,width:r.width,height:r.height,source_x:0,source_y:0,
            source_width:0,source_height:0,color:[0.;4],pixels:core::ptr::null(),bytes:0,stride:0,format:0,texture:core::ptr::null_mut(),publication:core::ptr::null_mut()};
        match draw.source {
            Source::Solid(c)=>{
                let channel=|v:u8| ((u32::from(v)*u32::from(c.a)+127)/255) as f32/255.;
                d.color=[channel(c.r),channel(c.g),channel(c.b),f32::from(c.a)/255.];
            }
            Source::Image{image,x,y}=>{
                d.source_x=x; d.source_y=y; d.source_width=image.width(); d.source_height=image.height();
                if let Some((publication,texture))=self.textures.get(&draw.id)
                    && publication.matches(image) {
                    d.texture=texture.as_ptr();
                } else {
                    d.pixels=image.bytes().as_ptr();
                }
                d.bytes=image.bytes().len(); d.stride=image.stride();
                d.format=match image.format(){PixelFormat::Rgba8Premultiplied=>37,PixelFormat::Bgra8Premultiplied=>44};
            }
            Source::GpuImage{image,x,y}=>{
                if !self.domain.owns(image) {return -13;}
                let Some((native,_))=self.publications.get(&image.serial()) else{return -13;};
                let (left,top)=image.origin();
                d.source_x=left+x; d.source_y=top+y; d.publication=native.as_ptr();
            }
        }
        draws.push(d);
    }
    let count=u32::try_from(draws.len()).expect("Intel desktop draw count");
    let mut output=core::ptr::null();
    let status=unsafe {aluminos_anv_session_draw(self.session,draws.as_mut_ptr(),count,slot,&mut output,bytes)};
    if status==0 {
        let mut retained=BTreeMap::new();
        for (draw,d) in scene.draws().zip(&draws) {
            if let Source::Image{image,..}=draw.source {
                let texture=NonNull::new(d.texture).expect("ANV desktop texture");
                if d.pixels.is_null() {self.textures.remove(&draw.id);}
                retained.insert(draw.id,(image.publication(),texture));
            }
        }
        for (_,(_,texture)) in core::mem::replace(&mut self.textures,retained) {
            unsafe {aluminos_anv_desktop_texture_release(self.session,texture.as_ptr())};
        }
        let Some(ptr)=NonNull::new(output.cast_mut()) else {return -13;};
        self.completed=Some((ptr,bytes));
    }
    status
}
}
