//! Controlled compositor qualification: immutable content, no browser, serial
//! output or readback inside measured intervals. Busy polling measures capacity,
//! not production CPU efficiency; the browser executor remains schedulable.
use super::*;
use aluminos_scene::{Color,CpuRenderer,Frame,Rect};
use crate::cxx_guest::{output,qualification_now_ns as now};
fn available(renderer:&SceneRenderer<'_>)->u64 {
    unsafe extern "C" {fn aluminos_nvk_scene_budget(scene:*mut c_void,total:*mut u64,available:*mut u64)->i32;}
    let mut total=0;let mut free=0;
    check(unsafe {aluminos_nvk_scene_budget(renderer.native.as_ptr(),&mut total,&mut free)}).unwrap();free
}
const ROUNDS:usize=4;
const FRAMES:usize=300;
struct Sample {round:usize,frame:usize,start:u64,captured:u64,submitted:u64,retired:u64,stamp:u64,polls:u64}

pub(super) fn run(gpu:&mut RetainedDisplay) {
    unsafe extern "C" {fn aluminos_nvk_scene_readback(scene:*mut c_void,out:*mut u8,bytes:usize,stride:usize)->i32;}
    let budget=gpu.render_vram_capacity().unwrap();
    let sysmem=gpu.render_sysmem_capacity().unwrap();
    let residency=gpu.render_residency().unwrap();
    let mut settled=None;
    let mode=gpu.render_scanout_surface().unwrap();let (w,h)=(mode.width,mode.height);
    let mut desktop=aluminos_desktop::Desktop::new(w,h).unwrap();
    let ww=(w/3).max(1);let wh=(h/3).max(1);
    let mut pixels=Frame::new(ww,wh,ww as usize*4).unwrap();
    for (i,p) in pixels.bytes_mut().chunks_exact_mut(4).enumerate() {p.copy_from_slice(&[(i%100) as u8,20,40,128]);}
    let image=pixels.freeze().unwrap();
    let mut samples=Vec::with_capacity(FRAMES);
    let mut previous_stamp=0;
    for round in 0..ROUNDS {
        let mut renderer=SceneRenderer::new(gpu).expect("benchmark Vulkan owner");
        let created=available(&renderer);
        let a=desktop.add_window(Rect{x:0,y:0,width:ww,height:wh},Color::rgba(100,40,20,255)).unwrap();
        let b=desktop.add_window(Rect{x:(w/2) as i32,y:(h/2) as i32,width:ww,height:wh},Color::rgba(20,40,100,128)).unwrap();
        desktop.set_content(a,image.clone()).unwrap();desktop.set_content(b,image.clone()).unwrap();
        // Warm upload and pipelines before timing. Recreating windows also
        // checks that retired texture identities cannot alias new publications.
        let (scene,_)=desktop.compose_pending::<_,aluminos_scene::Error>(|s,_|s.capture_composition(w,h)).unwrap();
        let warm=present(&mut renderer,&scene).unwrap();drop(scene);
        assert!(warm.uploaded>0);assert_eq!(warm.textures,2);
        let warmed=available(&renderer);
        for frame in 0..FRAMES {
            let start=now();
            desktop.set_bounds(a,Rect{x:((frame as u32*7)%(w-ww+1)) as i32,y:((frame as u32*3)%(h-wh+1)) as i32,width:ww,height:wh}).unwrap();
            let (scene,_)=desktop.compose_pending::<_,aluminos_scene::Error>(|s,_|s.capture_composition(w,h)).unwrap();
            let captured=now();
            renderer.submit_output(0,&scene).unwrap();drop(scene);
            let submitted=now();let mut polls=0;
            let result=loop {
                polls+=1;
                if let Some(r)=renderer.poll_output(0).unwrap() {break r;}
                assert!(now().saturating_sub(submitted)<2_000_000_000,"benchmark frame deadline");
                core::hint::spin_loop();
            };
            let retired=now();
            assert_eq!(result.uploaded,0,"immutable motion reuploaded pixels");assert_eq!(result.textures,2);
            assert!(result.stamp>previous_stamp);previous_stamp=result.stamp;
            samples.push(Sample{round,frame,start,captured,submitted,retired,stamp:result.stamp,polls});
        }
        let animated=available(&renderer);
        // Validate the final image outside the measured continuous sequence.
        let mut expected=Frame::new_with_format(w,h,w as usize*4,PixelFormat::Bgra8Premultiplied).unwrap();
        desktop.compose_pending::<_,aluminos_scene::Error>(|s,_|CpuRenderer.render_damage(s,&mut expected,&[Rect{x:0,y:0,width:w,height:h}])).unwrap();
        let mut observed=alloc::vec![0;expected.bytes().len()];
        check(unsafe {aluminos_nvk_scene_readback(renderer.native.as_ptr(),observed.as_mut_ptr(),observed.len(),expected.stride())}).unwrap();
        assert!(observed.iter().zip(expected.bytes()).all(|(&a,&b)|a.abs_diff(b)<=1),"benchmark final scanout");
        let readback=available(&renderer);
        desktop.remove_window(a).unwrap();desktop.remove_window(b).unwrap();
        let (scene,_)=desktop.compose_pending::<_,aluminos_scene::Error>(|s,_|s.capture_composition(w,h)).unwrap();
        let closed=present(&mut renderer,&scene).unwrap();assert_eq!(closed.textures,0);assert_eq!(closed.uploaded,0);
        drop(renderer);
        // Flush evidence between measured series, before any budget assertion.
        for s in samples.drain(..) {output(alloc::format!("AluminOS: MESA motion round={} frame={} start={} captured={} submitted={} retired={} stamp={} polls={}\n",s.round,s.frame,s.start,s.captured,s.submitted,s.retired,s.stamp,s.polls).as_bytes());}
        output(alloc::format!("AluminOS: MESA motion-pool round={round} created={created} warmed={warmed} animated={animated} readback={readback}\n").as_bytes());
        let after=gpu.render_residency().unwrap();let available=gpu.render_sysmem_capacity().unwrap();
        output(alloc::format!("AluminOS: MESA motion-memory round={round} free={} baseline-free={} context-bytes={} baseline-context={} memory={} vram={} views={} baseline-memory={} baseline-vram={} baseline-views={} payload-bytes={} baseline-payload={}\n",available.1,sysmem.1,after.3,residency.3,after.0,after.1,after.2,residency.0,residency.1,residency.2,after.4,residency.4).as_bytes());
        assert_eq!(gpu.render_vram_capacity().unwrap(),budget,"benchmark VRAM restoration");
        assert_eq!((after.0,after.1,after.2,after.4),(residency.0,residency.1,residency.2,residency.4),"benchmark live allocations");
        // The pool is process-wide: libc arenas and GPU page tables can
        // retain pages beyond a Vulkan device. Check payload ownership exactly
        // and require the whole pool to plateau across identical lifecycles.
        assert_eq!(sysmem.0,available.0);

        if let Some(first)=settled {if (available,after)!=first {output(b"AluminOS: MESA motion failure=process-pool-growth\n");crate::cxx_guest::qualification_failure();}}
        else {settled=Some((available,after));}
    }
    output(alloc::format!("AluminOS: MESA motion-done rounds={ROUNDS} frames={FRAMES} extent={w}x{h} upload-bytes=0 final-pixels=verified close=reclaimed vram-restored=1 sysmem=payload-reclaimed pool=plateau polling=busy\n").as_bytes());
}

fn present(renderer:&mut SceneRenderer<'_>,scene:&Composition)->Result<Presented,i32> {
    renderer.submit_output(0,scene)?;
    loop {
        if let Some(result)=renderer.poll_output(0)? {return Ok(result);}
        core::hint::spin_loop();
    }
}
