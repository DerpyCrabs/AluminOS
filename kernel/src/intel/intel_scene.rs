//! Intel compositor task's ownership of browser and shell image publications.
use alloc::{collections::BTreeMap,vec::Vec};
use aluminos_scene::{composition::DrawId, ImagePublication};
use core::{ffi::c_void,ptr::NonNull};
use aluminos_scene::{GpuImage,GpuImageDomain,GpuImageRetirement,PixelFormat};

unsafe extern "C" {
    fn aluminos_anv_session_draw(session:*mut c_void,draws:*mut DesktopDraw,count:u32,slot:u32,output:*mut *const u8,bytes:usize,rects:*const aluminos_scene::DamageRect,rect_count:u32,uploaded:*mut u64)->i32;
    fn aluminos_anv_desktop_texture_release(session:*mut c_void,texture:*mut c_void);
    fn aluminos_anv_session_import(session:*mut c_void,image:*const crate::mesa_gpu::PublishedGpuImage,out:*mut *mut c_void)->i32;
    fn aluminos_anv_session_release(session:*mut c_void,publication:*mut c_void)->i32;
}
#[repr(C)]
struct DesktopDraw {
    x:u32, y:u32, width:u32, height:u32, source_x:u32, source_y:u32, source_width:u32, source_height:u32,
    color:[f32;4], pixels:*const u8, bytes:usize, stride:usize, format:u32, shared_texture:u32, publication:*mut c_void, texture:*mut c_void, layer:u64, opacity:u32,
}

pub(crate) struct Renderer {
    session:*mut c_void,
    completed:Vec<Option<(NonNull<u8>,usize)>>,
    domain:GpuImageDomain,
    textures:Vec<BTreeMap<DrawId,(ImagePublication,NonNull<c_void>)>>,
    publications:BTreeMap<u64,(NonNull<c_void>,GpuImageRetirement)>,
}
impl Renderer {
    /// The owning compositor task keeps session and its device alive until all
    /// scene publications have been released and this renderer is dropped.
    pub(crate) unsafe fn new(session:*mut c_void,output_count:usize)->Self {
        Self {session,completed:alloc::vec![None;output_count],domain:Default::default(),textures:(0..output_count).map(|_|BTreeMap::new()).collect(),publications:BTreeMap::new()}
    }

    pub(crate) unsafe fn import(&mut self, image:&crate::mesa_gpu::PublishedGpuImage)->Result<GpuImage,i32> {
        let format=match image.format {
            37|43=>PixelFormat::Rgba8Premultiplied,44|50=>PixelFormat::Bgra8Premultiplied,_=>return Err(-11),
        };
        let (published,retirement)=self.domain.publish(image.width,image.height,format).map_err(|_|-1)?;
        let mut native=core::ptr::null_mut();
        let status=unsafe {aluminos_anv_session_import(self.session,image,&mut native)};
        if status!=0 {return Err(status);}
        self.publications.insert(published.serial(),(NonNull::new(native).expect("ANV publication"),retirement));
        Ok(published)
    }

    pub(crate) fn release_all(&mut self)->Result<(),i32> {
        for output in &mut self.textures {
            for (_,(_,texture)) in core::mem::take(output) {
                unsafe {aluminos_anv_desktop_texture_release(self.session,texture.as_ptr())};
            }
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

    pub(crate) fn pixels(&self,output:usize)->&[u8] {
        // The session owns this coherent mapping. Only the next exclusive
        // render can submit another write, and it waits for the copy fence.
        self.completed[output].map_or(&[], |(ptr,len)|unsafe {core::slice::from_raw_parts(ptr.as_ptr(),len)})
    }

    pub(crate) fn render(&mut self, scene:&aluminos_scene::composition::Composition, slot:u32, bytes:usize, rects:&[aluminos_scene::DamageRect])->Result<crate::mesa_gpu::Presented,i32> {
    if rects.is_empty() { return Err(-13); }
    let Some(completed)=self.completed.get_mut(slot as usize / 2) else {return Err(-13);};
    *completed=None;
    use aluminos_scene::{composition::Source,DamageRect,PixelFormat};
    self.collect()?;
    // Each output retains its own previous scene until its next submission.
    let textures=&mut self.textures[slot as usize / 2];
    let mut draws=Vec::with_capacity(scene.draws().len());
    let mut submitted_ids: Vec<(DrawId, Option<ImagePublication>)> = Vec::with_capacity(scene.draws().len());
    let mut live_ids: alloc::collections::BTreeSet<DrawId> = alloc::collections::BTreeSet::new();
    let mut uploads = BTreeMap::new();
    let mut sampled_gpu = alloc::collections::BTreeSet::new();
    for draw in scene.draws() {
        live_ids.insert(draw.id);
        let r=draw.destination;
        // Skip non-isolated draws completely outside every dirty rect; retain
        // their cached textures via live_ids so future dirty rects hit cache.
        if draw.isolation.is_none() {
            let draw_rect = DamageRect::new(r.x, r.y, r.width, r.height);
            if !rects.iter().any(|&dirty| dirty.intersects(draw_rect)) {
                continue;
            }
        }
        let mut d=DesktopDraw{layer:draw.isolation.map_or(0, |l| l.native_id()), opacity:draw.isolation.map_or(255, |l| u32::from(l.opacity)), x:r.x,y:r.y,width:r.width,height:r.height,source_x:0,source_y:0,
            source_width:0,source_height:0,color:[0.;4],pixels:core::ptr::null(),bytes:0,stride:0,format:0,shared_texture:0,texture:core::ptr::null_mut(),publication:core::ptr::null_mut()};
        let mut pub_meta = None;
        match draw.source {
            Source::Solid(c)=>{
                let channel=|v:u8| ((u32::from(v)*u32::from(c.a)+127)/255) as f32/255.;
                d.color=[channel(c.r),channel(c.g),channel(c.b),f32::from(c.a)/255.];
            }
            Source::Image{image,x,y}=>{
                pub_meta = Some(image.publication());
                d.source_x=x; d.source_y=y; d.source_width=image.width(); d.source_height=image.height();
                if let Some((publication,texture))=textures.get(&draw.id)
                    && publication.matches(image) {
                    d.texture=texture.as_ptr();
                } else if let Some(first) = uploads.get(&draw.id) {
                    d.shared_texture = *first;
                } else {
                    let Ok(index) = u32::try_from(draws.len() + 1) else { return Err(-13); };
                    uploads.insert(draw.id, index);
                    d.pixels=image.bytes().as_ptr();
                }
                d.bytes=image.bytes().len(); d.stride=image.stride();
                d.format=match image.format(){PixelFormat::Rgba8Premultiplied=>37,PixelFormat::Bgra8Premultiplied=>44};
            }
            Source::GpuImage{image,x,y}=>{
                if !self.domain.owns(image) {return Err(-13);}
                let Some((native,_))=self.publications.get(&image.serial()) else{return Err(-13);};
                sampled_gpu.insert(image.serial());
                let (left,top)=image.origin();
                d.source_x=left+x; d.source_y=top+y; d.publication=native.as_ptr();
            }
        }
        draws.push(d);
        submitted_ids.push((draw.id, pub_meta));
    }
    let count=u32::try_from(draws.len()).expect("Intel desktop draw count");
    let rect_count=u32::try_from(rects.len()).expect("Intel desktop dirty rect count");
    let mut output=core::ptr::null();
    let mut uploaded = 0;
    let status=unsafe {aluminos_anv_session_draw(self.session,draws.as_mut_ptr(),count,slot,&mut output,bytes,rects.as_ptr(),rect_count,&mut uploaded)};
    if status != 0 { return Err(status); }
    let (textures_used, cached_textures) = {
        let mut retained=BTreeMap::new();
        for ((draw_id, pub_meta), d) in submitted_ids.into_iter().zip(&draws) {
            if let Some(publication) = pub_meta {
                let texture=NonNull::new(d.texture).expect("ANV desktop texture");
                if d.shared_texture != 0 { continue; }
                if d.pixels.is_null() {textures.remove(&draw_id);}
                retained.insert(draw_id,(publication,texture));
            }
        }
        let sampled = retained.len() + sampled_gpu.len();
        // One CPU texture per draw id, even when clipped into several draws.
        let cached = retained.len() - uploads.len();
        // Keep cached textures for live off-damage draws so sub-rect updates do not churn uploads.
        for (draw_id, entry) in core::mem::take(textures) {
            if !retained.contains_key(&draw_id) && live_ids.contains(&draw_id) {
                retained.insert(draw_id, entry);
            } else {
                unsafe {aluminos_anv_desktop_texture_release(self.session,entry.1.as_ptr())};
            }
        }
        *textures = retained;
        let Some(ptr)=NonNull::new(output.cast_mut()) else {return Err(-13);};
        self.completed[slot as usize / 2]=Some((ptr,bytes));
        (sampled, cached)
    };
    let copied_pixels = rects.iter().map(|r| u64::from(r.width) * u64::from(r.height)).sum();
    Ok(crate::mesa_gpu::Presented {
        stamp: 0, uploaded, textures: textures_used, draws: draws.len(),
        copy: Some(crate::mesa_gpu::CopyStats { cached_textures, copied_pixels }),
    })
}
}
