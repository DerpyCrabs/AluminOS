//! Retained Desktop scene -> native Vulkan session. No browser State lock may
//! span these calls: Mesa can allocate, compile shaders and take scheduler locks.
use super::*;
use alloc::{collections::BTreeMap, vec::Vec};
use aluminos_scene::{GpuImage, GpuImageDomain, GpuImageRetirement, ImagePublication, PixelFormat};
use aluminos_scene::composition::{Composition, DrawId, ImageStorage, Source};
use core::{marker::PhantomData, ptr::NonNull};

#[repr(C)]
struct Draw {surface:*mut c_void,x:u32,y:u32,width:u32,height:u32,source_x:u32,source_y:u32,color:[f32;4],layer:u64,opacity:u32}
/// Producer-owned Vulkan image, same device/queue as this renderer. The
/// callback contract is nvk_native_scene_image.h; imported on the GPU task only.
#[repr(C)]
pub(crate) struct PublishedGpuImage {
    pub image:u64,pub format:u32,pub width:u32,pub height:u32,pub owner:*mut c_void,
    pub poll_ready:unsafe extern "C" fn(*mut c_void)->i32,
    pub release:unsafe extern "C" fn(*mut c_void),
}
unsafe extern "C" {
    fn aluminos_nvk_scene_import(scene:*mut c_void,image:*const PublishedGpuImage,out:*mut *mut c_void)->i32;
    fn aluminos_nvk_scene_create(owner:*mut c_void,ops:*const Operations,info:*const crate::nvidia_gsp_init::RenderInfo,out:*mut *mut c_void)->i32;
    fn aluminos_nvk_scene_destroy(scene:*mut c_void)->i32;
    fn aluminos_nvk_scene_try_direct(scene:*mut c_void,index:u32,surface:*mut c_void)->i32;
    fn aluminos_nvk_scene_begin_output(scene:*mut c_void,index:u32)->i32;
    fn aluminos_nvk_scene_render_ready(scene:*mut c_void)->i32;
    fn aluminos_nvk_scene_surface(scene:*mut c_void,width:u32,height:u32,format:u32,out:*mut *mut c_void)->i32;
    fn aluminos_nvk_scene_release(scene:*mut c_void,surface:*mut c_void)->i32;
    fn aluminos_nvk_scene_upload(scene:*mut c_void,surface:*mut c_void,pixels:*const u8,bytes:usize,stride:usize,copied:*mut u64)->i32;
    fn aluminos_nvk_scene_submit_rects(scene:*mut c_void,draws:*const Draw,count:u32,rects:*const aluminos_scene::DamageRect,rect_count:u32)->i32;
    fn aluminos_nvk_scene_poll_output(scene:*mut c_void,index:u32,stamp:*mut u64)->i32;
}
fn check(status:i32)->Result<(),i32> {if status==0 {Ok(())}else{Err(status)}}
struct Texture {native:NonNull<c_void>,width:u32,height:u32,format:PixelFormat,publication:Option<ImagePublication>}
struct ImportedImage { native:NonNull<c_void>, retirement:GpuImageRetirement }
pub(crate) struct SceneRenderer<'a> {
    native:NonNull<c_void>,width:u32,height:u32,textures:BTreeMap<DrawId,Texture>,draws:Vec<Draw>,failed:bool,pending:Vec<Option<Presented>>,extents:Vec<(u32,u32)>,
    gpu_domain:GpuImageDomain,gpu_images:BTreeMap<u64,ImportedImage>,
    _owner:PhantomData<&'a mut RetainedDisplay>,
}
#[derive(Debug)]
pub(crate) struct CopyStats {
    pub cached_textures: usize,
    pub copied_pixels: u64,
}
#[derive(Debug)]
pub(crate) struct Presented {
    pub stamp:u64, pub uploaded:u64, pub textures:usize, pub draws:usize,
    pub copy: Option<CopyStats>,
}
impl<'a> SceneRenderer<'a> {
    pub(crate) fn new(gpu:&'a mut RetainedDisplay)->Result<Self,i32> {
        let mode=gpu.render_scanout_surface().map_err(status)?;
        let mut extents=Vec::new();let mut pending=Vec::new();
        for index in 0..gpu.render_output_count() {
            let mode=gpu.render_output_surface(index).map_err(status)?;
            extents.push((mode.width,mode.height));pending.push(None);
        }
        let info=gpu.render_info().map_err(status)?;
        let ops=Operations::native();
        let mut native=core::ptr::null_mut();
        // SAFETY: C copies ops/info and exclusively borrows gpu until Drop. The
        // lifetime prevents any Rust access or movement of that owner meanwhile.
        check(unsafe {aluminos_nvk_scene_create((gpu as *mut RetainedDisplay).cast(),&ops,&info,&mut native)})?;
        Ok(Self {native:NonNull::new(native).ok_or(-3)?,width:mode.width,height:mode.height,
            textures:BTreeMap::new(),draws:Vec::new(),failed:false,pending,extents,gpu_domain:GpuImageDomain::default(),gpu_images:BTreeMap::new(),_owner:PhantomData})
    }
    /// Caller retains producer ownership on every error, including NOT_READY.
    /// On success the C session owns it until all scene leases and GPU work retire.
    /// SAFETY: producer callbacks retain the image and backing until release.
    pub(crate) unsafe fn import_gpu_image(&mut self,image:&PublishedGpuImage)->Result<GpuImage,i32> {
        if self.failed {return Err(-13);}
        if !self.render_ready()? {return Err(1);}
        let format=match image.format {37=>PixelFormat::Rgba8Premultiplied,44=>PixelFormat::Bgra8Premultiplied,_=>return Err(-11)};
        // Allocate publication metadata before transferring producer ownership.
        let (publication,retirement)=self.gpu_domain.publish(image.width,image.height,format).map_err(|_|-1)?;
        let mut native=core::ptr::null_mut();
        check(unsafe {aluminos_nvk_scene_import(self.native.as_ptr(),image,&mut native)})?;
        // A successful import always returns a non-null surface by its ABI.
        self.gpu_images.insert(publication.serial(),ImportedImage {native:NonNull::new(native).expect("imported GPU image"),retirement});
        Ok(publication)
    }
    /// Release dead scene leases even when no new frame is submitted. A producer
    /// with a bounded pool must be able to reclaim a slot before drawing again.
    /// All foreign destructors remain confined to the GPU task, after retirement.
    pub(crate) fn collect_gpu_images(&mut self)->Result<usize,i32> {
        if self.failed || !self.render_ready()? {return Err(-13);}
        // Keep offscreen publications cached. A window moving out and back in
        // still owns its texture; only removed/replaced leaves retire resources.
        // No submitted frame remains here. Weak leases cannot run foreign
        // destructors under UI locks; all resource release happens on this task.
        let gpu_retired:Vec<_>=self.gpu_images.iter().filter_map(|(&id,image)|image.retirement.retired().then_some(id)).collect();
        let mut gpu_retired_count=0;
        for id in gpu_retired {
            let image=&self.gpu_images[&id];
            let status=unsafe {aluminos_nvk_scene_release(self.native.as_ptr(),image.native.as_ptr())};
            if status==1 { continue; }
            check(status)?;
            gpu_retired_count+=1;
            self.gpu_images.remove(&id);
        }
        Ok(gpu_retired_count)
    }
    pub(crate) fn render_ready(&mut self)->Result<bool,i32> {
        if self.failed {return Err(-4);}
        match unsafe {aluminos_nvk_scene_render_ready(self.native.as_ptr())} {
            0=>Ok(true),1=>Ok(false),error=>{self.failed=true;Err(error)},
        }
    }
    /// One output frame; GPU readers retire before another frame can record,
    /// but display retirement remains independent for every output.
    pub(crate) fn submit_output(&mut self,index:usize,scene:&Composition)->Result<(),i32> {
        self.submit_region(index,scene,aluminos_scene::DamageRegion::Full)
    }
    fn submit_region(&mut self,index:usize,scene:&Composition,region:aluminos_scene::DamageRegion)->Result<(),i32>{
        let (width, height) = scene.extent();
        let rects = region.disjoint_rects(width, height);
        if rects.is_empty() { return Err(-13); }
        if self.failed {return Err(-4);}
        if self.extents.get(index)!=Some(&scene.extent()) || self.pending[index].is_some() {return Err(-13);}
        if !self.render_ready()? {return Err(1);}
        for draw in scene.draws() {
            if let Source::GpuImage {image,..}=draw.source {
                if !self.gpu_domain.owns(image) || !self.gpu_images.contains_key(&image.serial()) {return Err(-13);}
            }
        }
        match self.present_inner(index,scene,&rects) {
            Ok(result)=>{self.pending[index]=Some(result);Ok(())},
            Err(error)=>{self.failed=true;Err(error)},
        }
    }
    pub(crate) fn poll_output(&mut self,index:usize)->Result<Option<Presented>,i32> {
        if self.failed {return Err(-4);}
        if self.pending.get(index).is_none_or(|p|p.is_none()) {return Err(-13);}
        let mut stamp=0;
        match unsafe {aluminos_nvk_scene_poll_output(self.native.as_ptr(),index as u32,&mut stamp)} {
            0=>{
                let mut result=self.pending[index].take().unwrap();
                result.stamp=stamp;
                // The flip may have released the last display reader of a
                // closed swapchain. Wake its producer even on a static desktop.
                if self.render_ready()? { self.collect_gpu_images()?; }
                Ok(Some(result))
            },
            1=>Ok(None),error=>{self.failed=true;Err(error)},
        }
    }
    fn present_inner(&mut self,index:usize,scene:&Composition,rects:&[aluminos_scene::DamageRect])->Result<Presented,i32> {
        self.collect_gpu_images()?;
        if let Some(image)=scene.direct_scanout_image() {
            let surface=self.gpu_images.get(&image.serial()).ok_or(-13)?.native;
            match unsafe {aluminos_nvk_scene_try_direct(self.native.as_ptr(),index as u32,surface.as_ptr())} {
                0=>return Ok(Presented{stamp:0,uploaded:0,textures:self.gpu_images.len()+self.textures.len(),draws:0,copy:None}),
                -8 | -11 => (), // unsupported allocation or display format
                error=>return Err(error),
            }
        }
        let mut retired=Vec::new();
        for (&id,t) in &self.textures {
            let image=scene.image_info(id);
            if image.is_none_or(|i|i.storage!=ImageStorage::Cpu || i.width!=t.width || i.height!=t.height || i.format!=t.format) {retired.push(id);}
        }
        for id in retired {
            let t=self.textures.get(&id).expect("retained texture");
            check(unsafe {aluminos_nvk_scene_release(self.native.as_ptr(),t.native.as_ptr())})?;
            self.textures.remove(&id);
        }
        let source=scene.draws();
        if source.len()>u32::MAX as usize {return Err(-1);}
        self.draws.clear();self.draws.try_reserve(source.len()).map_err(|_|-1)?;
        for draw in scene.draws() {
            if let Source::Image {image,..}=draw.source {
                if !self.textures.contains_key(&draw.id) {
                    let mut texture=core::ptr::null_mut();
                    let format=match image.format() {PixelFormat::Rgba8Premultiplied=>37,PixelFormat::Bgra8Premultiplied=>44};
                    check(unsafe {aluminos_nvk_scene_surface(self.native.as_ptr(),image.width(),image.height(),format,&mut texture)})?;
                    self.textures.insert(draw.id,Texture {native:NonNull::new(texture).ok_or(-3)?,width:image.width(),height:image.height(),format:image.format(),publication:None});
                }
            }
        }
        check(unsafe {aluminos_nvk_scene_begin_output(self.native.as_ptr(),index as u32)})?;
        let mut uploaded=0;
        for draw in source {
            let r=draw.destination;
            let mut native=Draw {layer:draw.isolation.map_or(0, |l| l.native_id()), opacity:draw.isolation.map_or(255, |l| u32::from(l.opacity)), surface:core::ptr::null_mut(),x:r.x,y:r.y,width:r.width,height:r.height,source_x:0,source_y:0,color:[0.;4]};
            match draw.source {
                Source::GpuImage {image,x,y}=>{
                    if !self.gpu_domain.owns(image) {return Err(-13);}
                    let retained=self.gpu_images.get(&image.serial()).ok_or(-13)?;
                    let (origin_x,origin_y)=image.origin();
                    native.surface=retained.native.as_ptr();native.source_x=origin_x+x;native.source_y=origin_y+y;
                },
                Source::Solid(color)=>{
                    // Match CpuRenderer's integer premultiplication before
                    // converting channels to Vulkan UNORM blend inputs.
                    let a=u32::from(color.a);
                    native.color=[((u32::from(color.r)*a+127)/255) as f32/255.,((u32::from(color.g)*a+127)/255) as f32/255.,
                        ((u32::from(color.b)*a+127)/255) as f32/255.,color.a as f32/255.];
                },
                Source::Image {image,x,y}=>{
                    let t=self.textures.get_mut(&draw.id).expect("prepared texture");
                    if !t.publication.as_ref().is_some_and(|p|p.matches(image)) {
                        let mut copied=0;
                        // C copies only dirty tiles into persistent staging.
                        // Pixels are borrowed for this call, never across submit.
                        check(unsafe {aluminos_nvk_scene_upload(self.native.as_ptr(),t.native.as_ptr(),image.bytes().as_ptr(),image.bytes().len(),image.stride(),&mut copied)})?;
                        uploaded+=copied;t.publication=Some(image.publication());
                    }
                    native.surface=t.native.as_ptr();native.source_x=x;native.source_y=y;
                },
            }
            self.draws.push(native);
        }
        check(unsafe {aluminos_nvk_scene_submit_rects(self.native.as_ptr(),self.draws.as_ptr(),self.draws.len() as u32,rects.as_ptr(),rects.len() as u32)})?;
        Ok(Presented {stamp:0,uploaded,textures:self.textures.len()+self.gpu_images.len(),draws:self.draws.len(),copy:None})
    }
}
impl Drop for SceneRenderer<'_> {
    fn drop(&mut self) {
        // A failed C teardown still borrows the native owner. Never unwind or
        // return that borrow: even quarantined DMA needs its callback address.
        if unsafe {aluminos_nvk_scene_destroy(self.native.as_ptr())}!=0 {
            crate::application_runtime::fatal("gpu-scene-retirement-failed");
        }
    }
}

pub(crate) fn qualify(gpu:&mut RetainedDisplay,skia:bool) {
    if skia {
        unsafe extern "C" {fn aluminos_skia_qualify(scene:*mut c_void,owner:*mut c_void,
            receive:unsafe extern "C" fn(*mut c_void,*const PublishedGpuImage,u32)->i32)->i32;}
        let mut renderer=SceneRenderer::new(gpu).expect("Skia native Vulkan session");
        let result=unsafe {aluminos_skia_qualify(renderer.native.as_ptr(),(&mut renderer as *mut SceneRenderer<'_>).cast(),qualify_gpu_publication)};
        if result!=0 {
            crate::cxx_guest::output(alloc::format!("AluminOS: SKIA qualification failed code={result}\nAluminOS: TEST FAIL\n").as_bytes());
            panic!("Skia retained GPU rendering");
        }
        drop(renderer);
    }
    qualify_outputs(gpu);
    qualify_frames(gpu);
    benchmark::run(gpu);
}

fn qualify_outputs(gpu:&mut RetainedDisplay) {
    use aluminos_scene::{Color,Content,Frame,Node,Point,Rect,Scene};
    unsafe extern "C" {fn aluminos_nvk_scene_readback_output(scene:*mut c_void,index:u32,out:*mut u8,bytes:usize,stride:usize)->i32;}
    let mut renderer=SceneRenderer::new(gpu).expect("multi-output compositor");
    unsafe extern "C" {fn aluminos_nvk_scene_qualify_borrowed(scene:*mut c_void)->bool;}
    // SAFETY: idle renderer retains the device/queue throughout both borrowed
    // sessions; subsequent frames below exercise that same device after teardown.
    assert!(unsafe {aluminos_nvk_scene_qualify_borrowed(renderer.native.as_ptr())},"application-device compositor pixels and teardown");
    crate::cxx_guest::output(b"AluminOS: borrowed-device compositor pixel verification passed\n");
    let extents=renderer.extents.clone();let count=extents.len();
    let mut x=0;let mut viewports=Vec::new();
    for &(width,height) in &extents {viewports.push(Rect{x,y:0,width,height});x+=width as i32;}
    let mut scene=Scene::new();
    scene.insert(None,Node{content:Content::Solid{width:x as u32,height:extents.iter().map(|m|m.1).max().unwrap(),color:Color::rgba(16,32,48,255)},..Node::group()}).unwrap();
    let mut image=Frame::new(32,32,128).unwrap();
    for pixel in image.bytes_mut().chunks_exact_mut(4) {pixel.copy_from_slice(&[200,80,40,255]);}
    let image_x=extents[0].0 as i32-16;
    scene.insert(None,Node{position:Point{x:image_x,y:20},content:Content::Image(image.freeze().unwrap()),clip:None}).unwrap();
    let packets:Vec<_>=viewports.iter().map(|r|scene.capture_viewport(*r).unwrap()).collect();
    let mut uploaded=0;let mut overlaps=0;
    for _ in 0..12 {
        for (index,packet) in packets.iter().enumerate() {
            while !renderer.render_ready().unwrap() {core::hint::spin_loop();}
            renderer.submit_output(index,packet).expect("independent output submit");
        }
        let last=count-1;
        loop {if let Some(result)=renderer.poll_output(last).unwrap() {uploaded+=result.uploaded;break;}}
        if count>1 {
            assert!(renderer.pending[..last].iter().all(Option::is_some));
            renderer.submit_output(last,&packets[last]).expect("reacquire before peer retirement");
            loop {if let Some(result)=renderer.poll_output(last).unwrap() {uploaded+=result.uploaded;break;}}
            overlaps+=1;
        }
        for index in 0..last {loop {if let Some(result)=renderer.poll_output(index).unwrap() {uploaded+=result.uploaded;break;}}}
    }
    assert_eq!(uploaded,4096,"one shared texture upload across outputs");
    for (index,viewport) in viewports.iter().enumerate() {
        let (w,h)=extents[index];let mut pixels=alloc::vec![0u8;w as usize*h as usize*4];
        check(unsafe {aluminos_nvk_scene_readback_output(renderer.native.as_ptr(),index as u32,pixels.as_mut_ptr(),pixels.len(),w as usize*4)}).expect("per-output composed pixels");
        for y in 0..h {for x in 0..w {
            let global=i64::from(viewport.x)+i64::from(x);
            let expected=if global>=i64::from(image_x)&&global<i64::from(image_x)+32&&(20..52).contains(&y) {[40,80,200,255]}else{[48,32,16,255]};
            let at=(y as usize*w as usize+x as usize)*4;
            assert_eq!(&pixels[at..at+4],&expected,"output={index} x={x} y={y}");
        }}
    }
    drop(renderer);
    crate::cxx_guest::output(alloc::format!("AluminOS: MESA desktop-outputs count={count} rounds=12 overlap={overlaps} upload-bytes={uploaded} textures=shared pixels=verified\n").as_bytes());
}

unsafe extern "C" fn qualify_gpu_publication(owner:*mut c_void,source:*const PublishedGpuImage,format:u32)->i32 {
    use aluminos_scene::{Content,Node,Point,Scene};
    // SAFETY: synchronous qualification callback; the caller lends this exact
    // renderer and transfers the producer image reference for this invocation.
    let renderer=unsafe {&mut *owner.cast::<SceneRenderer<'_>>()};
    let source=unsafe {&*source};
    let image=match unsafe {renderer.import_gpu_image(source)} {
        Ok(image)=>image,
        Err(error)=>{unsafe {(source.release)(source.owner)};return error;},
    };
    let mut scene=Scene::new();
    let id=scene.insert(None,Node {content:Content::GpuImage(image),..Node::group()}).unwrap();
    let (width,height)=(renderer.width,renderer.height);assert!(width>=128&&height>=96);
    assert!(format==37||format==44);
    let mut foreign_domain=GpuImageDomain::default();
    let (foreign,_)=foreign_domain.publish(80,64,PixelFormat::Rgba8Premultiplied).unwrap();
    let mut foreign_scene=Scene::new();
    foreign_scene.insert(None,Node{content:Content::GpuImage(foreign),..Node::group()}).unwrap();
    assert_eq!(renderer.submit_output(0,&foreign_scene.capture_composition(width,height).unwrap()),Err(-13));
    assert!(!renderer.failed && renderer.pending.iter().all(Option::is_none),"foreign publication must not poison the renderer");
    let mut pixels=alloc::vec![0u32;width as usize*height as usize];
    unsafe extern "C" {fn aluminos_nvk_scene_readback(scene:*mut c_void,out:*mut u8,bytes:usize,stride:usize)->i32;}
    // Original image, nested offset viewport clipped by the output, then retirement.
    let views=[(0i32,0i32,80u32,64u32,0u32,0u32),(-5,-4,40,30,7,8),(0,0,0,0,0,0)];
    for (frame,&(left,top,view_width,view_height,origin_x,origin_y)) in views.iter().enumerate() {
        if frame==1 {
            let mut node=scene.get(id).unwrap().clone();
            let Content::GpuImage(image)=&node.content else {panic!("GPU content");};
            node.content=Content::GpuImage(image.region(4,6,52,40).unwrap().region(3,2,40,30).unwrap());
            node.position=Point{x:left,y:top};scene.update(id,node).unwrap();
        }
        if frame==2 {
            scene.remove(id).unwrap();
            assert_eq!(renderer.collect_gpu_images().unwrap(),1,"reclaim producer slot without another submission");
            assert_eq!(renderer.collect_gpu_images().unwrap(),0,"publication released exactly once");
        }
        let packet=scene.capture_composition(width,height).unwrap();
        renderer.submit_output(0,&packet).expect("retained Skia image submission");
        drop(packet); // The backend keeps GPU resources through retirement.
        assert_eq!(renderer.collect_gpu_images(),Err(-13),"never release during an in-flight frame");
        assert_eq!(renderer.gpu_images.len(),if frame<2 {1}else{0});
        let result=loop {if let Some(result)=renderer.poll_output(0).expect("Skia scene retirement") {break result;}core::hint::spin_loop();};
        assert_eq!(result.uploaded,0,"GPU publications must not upload CPU pixels");
        assert_eq!(renderer.collect_gpu_images().unwrap(),0,"live scene publication stays reusable");
        check(unsafe {aluminos_nvk_scene_readback(renderer.native.as_ptr(),pixels.as_mut_ptr().cast(),pixels.len()*4,width as usize*4)}).expect("Skia final scanout oracle");
        for y in 0..96 {for x in 0..128 {
            let local_x=x as i32-left;let local_y=y as i32-top;
            let expected=if frame<2 && local_x>=0 && local_x<view_width as i32 && local_y>=0 && local_y<view_height as i32 {
                let source_x=origin_x+local_x as u32;let source_y=origin_y+local_y as u32;
                let red=source_x>=8&&source_x<40&&source_y>=8&&source_y<32;
                if red!=(format==44) {0xff0000ff}else{0xffff0000}
            }else{0};
            assert_eq!(pixels[y*width as usize+x],expected,"Skia retained frame={frame} x={x} y={y}");
        }}
    }
    0
}

fn qualify_frames(gpu:&mut RetainedDisplay) {
    use aluminos_scene::{Color,CpuRenderer,Frame,Rect};
    unsafe extern "C" {
        fn aluminos_nvk_scene_pending_submission(scene:*mut c_void,serial:*mut u64,refs:*mut u64)->i32;
        fn aluminos_nvk_scene_readback(scene:*mut c_void,out:*mut u8,bytes:usize,stride:usize)->i32;}
    let budget=gpu.render_vram_capacity().expect("desktop budget");
    let mut renderer=SceneRenderer::new(gpu).expect("desktop Vulkan owner");
    let (w,h)=(renderer.width,renderer.height);
    let mut desktop=aluminos_desktop::Desktop::new(w,h).expect("native desktop");
    let ww=(w/3).max(64).min(w);let wh=(h/3).max(64).min(h);
    let first=Rect{x:0,y:0,width:ww,height:wh};
    let second=Rect{x:(w-ww) as i32/2,y:(h-wh) as i32/2,width:ww,height:wh};
    let a=desktop.add_window(first,Color::rgba(100,40,20,255)).unwrap();
    let b=desktop.add_window(second,Color::rgba(20,40,100,128)).unwrap();
    let mut content=Frame::new(ww,wh,ww as usize*4).unwrap();
    for (i,p) in content.bytes_mut().chunks_exact_mut(4).enumerate() {
        p.copy_from_slice(&[(i%100) as u8,20,40,128]);
    }
    let mut transient=Frame::new(16,8,64).unwrap();
    for p in transient.bytes_mut().chunks_exact_mut(4) {p.copy_from_slice(&[80,20,40,128]);}
    let transient=transient.freeze().unwrap();
    let image=content.freeze().unwrap();
    desktop.set_content(a,image.clone()).unwrap();
    desktop.set_content(b,image).unwrap();
    let mut expected=Frame::new_with_format(w,h,w as usize*4,PixelFormat::Bgra8Premultiplied).unwrap();
    let mut observed=alloc::vec![0u8;w as usize*h as usize*4];
    let mut last_stamp=0;let mut total=0;
    for step in 0..5 {
        if step==1 {desktop.set_bounds(a,Rect{x:(w-ww) as i32,y:0,..first}).unwrap();}
        if step<2 {
            let viewport=desktop.bounds(a).unwrap();
            desktop.set_transient_image(Some((&transient,aluminos_scene::Point{x:-4,y:36},viewport,&[viewport,viewport]))).unwrap();
        } else {desktop.set_transient_image(None).unwrap();}
        if step==2 {
            let mut replacement=Frame::new(ww,wh,ww as usize*4).unwrap();
            for (i,p) in replacement.bytes_mut().chunks_exact_mut(4).enumerate() {p.copy_from_slice(&[(i%100) as u8,20,40,128]);}
            replacement.bytes_mut()[0..4].copy_from_slice(&[1,2,3,128]);
            desktop.set_content(a,replacement.freeze().unwrap()).unwrap();
        }
        if step==3 {desktop.set_bounds(b,Rect{width:ww.saturating_sub(8).max(64),height:wh.saturating_sub(8).max(64),..second}).unwrap();}
        if step==4 {desktop.remove_window(a).unwrap();desktop.remove_window(b).unwrap();}
        let (scene,_) = desktop.compose_pending::<_,aluminos_scene::Error>(|scene,_| {
            CpuRenderer.render_damage(scene,&mut expected,&[Rect{x:0,y:0,width:w,height:h}])?;
            scene.capture_composition(w,h)
        }).expect("owned desktop composition");
        if step==1 {desktop.set_bounds(a,first).unwrap();}
        // No Desktop borrow survives the handoff into Mesa. The immutable
        // packet retains upload inputs only until submit has copied them.
        let result = {
            renderer.submit_output(0,&scene).expect("native desktop GPU submission");
            let mut serial=0;let mut refs=0;
            check(unsafe {aluminos_nvk_scene_pending_submission(renderer.native.as_ptr(),&mut serial,&mut refs)}).expect("submitted GPU ownership");
            assert!(serial!=0 && refs!=0,"QueueSubmit must retain commands before GPU retirement");
            assert_eq!(renderer.submit_output(0,&scene).unwrap_err(),-13,"pending scene must not resubmit");
            drop(scene); // GPU execution may still be pending; CPU inputs are no longer borrowed.
            loop {
                if let Some(result)=renderer.poll_output(0).expect("native desktop GPU retirement") {break result;}
                core::hint::spin_loop();
            }
        };
        assert!(result.stamp>last_stamp);last_stamp=result.stamp;total+=result.uploaded;
        if step==1 || step==3 || step==4 {assert_eq!(result.uploaded,0,"geometry must not upload content");}
        if step==2 {assert!(result.uploaded>0 && result.uploaded<=32*32*4,"one dirty tile");}
        assert_eq!(result.textures,if step<2 {3}else if step<4 {2}else{0},"transient and closed windows retire GPU images");
        check(unsafe {aluminos_nvk_scene_readback(renderer.native.as_ptr(),observed.as_mut_ptr(),observed.len(),w as usize*4)}).expect("presented desktop readback");
        for (i,(&actual,&want)) in observed.iter().zip(expected.bytes()).enumerate() {
            if actual.abs_diff(want)>1 {panic!("desktop step={step} byte={i} actual={actual} expected={want}");}
        }
        crate::cxx_guest::output(alloc::format!("AluminOS: MESA desktop frame={step} extent={w}x{h} upload-bytes={} textures={} draws={} pixels=verified stamp={}\n",result.uploaded,result.textures,result.draws,result.stamp).as_bytes());
    }
    crate::cxx_guest::output(b"AluminOS: MESA desktop-transient frames=2 clipped=verified motion=zero-upload clear=reclaimed\n");
    crate::cxx_guest::output(b"AluminOS: MESA desktop-handoff frames=5 producer=independent inputs=released-before-retirement\n");
    crate::cxx_guest::output(b"AluminOS: MESA desktop-queue frames=5 submit=deferred commands=retained retirement=fence-poll\n");
    assert_eq!(renderer.poll_output(0).unwrap_err(),-13,"scene completion consumed once");
    drop(renderer);
    assert_eq!(gpu.render_vram_capacity().unwrap(),budget,"desktop VRAM restoration");
    crate::cxx_guest::output(alloc::format!("AluminOS: MESA desktop frames=5 upload-bytes={total} motion=zero-upload resize=zero-upload close=reclaimed scanout=verified vram-restored=1\n").as_bytes());
}

#[path="mesa_scene_benchmark.rs"]
mod benchmark;

/// Stable native owner plus its exclusive C session. The box allocation stays
/// fixed when this Rust wrapper moves; session destruction precedes GPU release.
pub(crate) struct OwnedRenderer {
    renderer:Option<SceneRenderer<'static>>,
    gpu:Option<alloc::boxed::Box<RetainedDisplay>>,
}
impl OwnedRenderer {
    pub(crate) fn restore_queue(&mut self)->Result<(),i32>{
        unsafe extern "C"{fn aluminos_nvk_scene_restore_queue(scene:*mut c_void)->i32;}
        match unsafe{aluminos_nvk_scene_restore_queue(self.renderer.as_ref().ok_or(-13)?.native.as_ptr())}{
            0=>Ok(()),error=>Err(error),
        }
    }
    pub(crate) fn yield_primary_output(&mut self)->Result<bool,i32>{
        unsafe extern "C"{fn aluminos_nvk_scene_yield_output(scene:*mut c_void,index:u32)->i32;}
        match unsafe{aluminos_nvk_scene_yield_output(self.renderer.as_ref().ok_or(-13)?.native.as_ptr(),0)}{
            0=>Ok(true),1=>Ok(false),error=>Err(error),
        }
    }
    pub(crate) fn new(mut gpu:alloc::boxed::Box<RetainedDisplay>)->Result<Self,i32> {
        initialize(&mut gpu)?;
        let (info,mode)={
            let info=gpu.render_info().map_err(status)?;
            let (_,_,timing)=gpu.render_output_mode(0).map_err(status)?;
            let mode=crate::native_window::Output{geometry:crate::native_window::Geometry{x:0,y:0,width:timing.width,height:timing.height},refresh:timing.refresh_millihz().ok_or(-3)?};
            (info,mode)
        };
        let ptr=&mut *gpu as *mut RetainedDisplay;
        // SAFETY: private box stays allocated and inaccessible for the entire
        // session. Drop explicitly ends its borrow before dropping the box.
        let renderer=SceneRenderer::new(unsafe {&mut *ptr})?;
        {
            unsafe extern "C" {fn aluminos_nvk_scene_owner(scene:*mut c_void)->*mut c_void;}
            let owner=unsafe{aluminos_nvk_scene_owner(renderer.native.as_ptr())};
            crate::desktop_window::install_nvidia(owner as usize,info,mode);
        }
        Ok(Self {renderer:Some(renderer),gpu:Some(gpu)})
    }
    pub(crate) fn submit_output(&mut self,index:usize,scene:&Composition,region:aluminos_scene::DamageRegion)->Result<(),i32> {self.renderer.as_mut().ok_or(-13)?.submit_region(index,scene,region)}
    pub(crate) fn poll_output(&mut self,index:usize)->Result<Option<Presented>,i32> {self.renderer.as_mut().ok_or(-13)?.poll_output(index)}
    pub(crate) fn render_ready(&mut self)->Result<bool,i32> {self.renderer.as_mut().ok_or(-13)?.render_ready()}

    pub(crate) fn collect_gpu_images(&mut self)->Result<usize,i32> {
        self.renderer.as_mut().ok_or(-13)?.collect_gpu_images()
    }
    pub(crate) fn allocated_memory_bytes(&self)->Result<(u64,u64),i32> {
        unsafe extern "C" {fn aluminos_nvk_scene_memory_usage(scene:*mut c_void,sysmem:*mut u64,vram:*mut u64)->i32;}
        let mut sysmem=0;let mut vram=0;
        // SAFETY: the owned scene remains live; both counters are call-local.
        check(unsafe {aluminos_nvk_scene_memory_usage(self.renderer.as_ref().ok_or(-13)?.native.as_ptr(),&mut sysmem,&mut vram)})?;
        Ok((sysmem,vram))
    }
    /// SAFETY: the caller supplies writable storage for aluminos_skia_context;
    /// all uses of its borrowed handles end before this renderer is destroyed.
    pub(crate) unsafe fn skia_context(&mut self,out:*mut c_void)->Result<(),i32> {
        unsafe extern "C" {fn aluminos_nvk_scene_skia_context(scene:*mut c_void,out:*mut c_void)->i32;}
        check(unsafe {aluminos_nvk_scene_skia_context(self.renderer.as_ref().ok_or(-13)?.native.as_ptr(),out)})
    }
    /// SAFETY: caller transfers producer ownership only on success, following
    /// PublishedGpuImage's device, readiness and callback lifetime contract.
    pub(crate) unsafe fn import_gpu_image(&mut self,image:&PublishedGpuImage)->Result<GpuImage,i32> {
        unsafe {self.renderer.as_mut().ok_or(-13)?.import_gpu_image(image)}
    }
    pub(crate) fn gpu_times(&self)->Result<Option<(u64,u64)>,i32> {
        unsafe extern "C" {fn aluminos_nvk_scene_gpu_times(scene:*mut c_void,render:*mut u64,copy:*mut u64)->i32;}
        let renderer=self.renderer.as_ref().ok_or(-13)?;
        let (mut render,mut copy)=(0,0);
        match unsafe {aluminos_nvk_scene_gpu_times(renderer.native.as_ptr(),&mut render,&mut copy)} {
            0=>Ok(Some((render,copy))),1=>Ok(None),error=>Err(error),
        }
    }
    /// Caller has retired the last frame. End the C borrow before returning
    /// exclusive ownership for native firmware shutdown.
    pub(crate) fn into_device(mut self)->alloc::boxed::Box<RetainedDisplay> {
        crate::desktop_window::uninstall();
        drop(self.renderer.take());
        self.gpu.take().expect("native compositor owner")
    }
    /// Diagnostic only: capture the retired scanout for browser qualification.
    /// Ordinary frames never allocate or read back CPU output.
    pub(crate) fn capture_scanout(&mut self)->Result<(u32,u32,Vec<u8>),i32> {
        unsafe extern "C" {fn aluminos_nvk_scene_readback_output(scene:*mut c_void,index:u32,out:*mut u8,bytes:usize,stride:usize)->i32;}
        let renderer=self.renderer.as_ref().ok_or(-13)?;
        if renderer.pending[0].is_some() || renderer.failed {return Err(-13);}
        let (width,height)=(renderer.width,renderer.height);
        let stride=(width as usize).checked_mul(4).ok_or(-13)?;
        let mut observed=alloc::vec![0u8;stride.checked_mul(height as usize).ok_or(-13)?];
        // SAFETY: the completed scene remains owned throughout this synchronous
        // diagnostic readback; the output covers its exact BGRA8 extent.
        check(unsafe {aluminos_nvk_scene_readback_output(renderer.native.as_ptr(),0,observed.as_mut_ptr(),observed.len(),stride)})?;
        Ok((width,height,observed))
    }
    pub(crate) fn verify_scanout(&mut self,expected:&aluminos_scene::Frame)->Result<Vec<u8>,i32> {
        let (width,height,observed)=self.capture_scanout()?;
        if width!=expected.width() || height!=expected.height() || observed.len()!=expected.bytes().len()
            || expected.stride()!=width as usize*4 {return Err(-13);}
        if observed.iter().zip(expected.bytes()).any(|(&a,&b)|a.abs_diff(b)>1) {return Err(-13);}
        Ok(observed)
    }
}
impl Drop for OwnedRenderer {
    fn drop(&mut self) {
        // End the C session before its borrowed native allocation is released.
        drop(self.renderer.take());
    }
}
