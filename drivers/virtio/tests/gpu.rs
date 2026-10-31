mod support;
use aluminos_virtio::{Error, Width, gpu::Driver};
use support::*;

fn gpu_model() -> (Backend, std::rc::Rc<std::cell::RefCell<Model>>) {
    let (b, m) = model();
    write(&mut m.borrow_mut().cfg, 2, Width::U16, 0x1050);
    write(&mut m.borrow_mut().cfg, 0x88 + 12, Width::U32, 16);
    (b, m)
}

#[test]
fn gpu_initializes_two_queues_and_queries_fenced_display_info() {
    let (b, m) = gpu_model();
    let mut driver = Driver::initialize(b, 8).unwrap();
    assert!(m.borrow().queues.iter().all(|q| q.enabled));
    let modes = driver.display_info(8).unwrap();
    assert_eq!(
        (modes[0].width, modes[0].height, modes[0].enabled),
        (1024, 768, true)
    );
    assert!(modes[1..].iter().all(|m| !m.enabled));
    driver.display_info(8).unwrap();
    assert_eq!(m.borrow().gpu_commands, [0x100, 0x100]);
    assert_eq!(m.borrow().gpu_fences, [1, 2]);
}

#[test]
fn gpu_rejects_wrong_identity_and_invalid_scanout_count() {
    let (b, _) = model();
    assert!(matches!(Driver::initialize(b, 8), Err(Error::Unsupported)));
    for count in [0, 17] {
        let (b, m) = gpu_model();
        m.borrow_mut().gpu_scanouts = count;
        assert!(matches!(Driver::initialize(b, 8), Err(Error::Config)));
        assert!(!m.borrow().backend_dropped);
    }
}

#[test]
fn gpu_rejects_unfenced_wrong_fence_short_and_error_responses() {
    // Each injected response breaks a different required part of completion.
    for fault in 1..=5 {
        let (b, m) = gpu_model();
        let mut driver = Driver::initialize(b, 8).unwrap();
        m.borrow_mut().gpu_fault = fault;
        assert!(driver.display_info(8).is_err());
        let commands = m.borrow().gpu_commands.len();
        assert!(driver.display_info(8).is_err());
        assert_eq!(m.borrow().gpu_commands.len(), commands);
        drop(driver);
        assert!(!m.borrow().backend_dropped);
        assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
    }
}

#[test]
fn gpu_partial_initialization_and_doorbell_failure_keep_owners() {
    let (b, m) = gpu_model();
    m.borrow_mut().fail_allocation = Some(1);
    assert!(matches!(Driver::initialize(b, 8), Err(Error::Backend)));
    assert!(!m.borrow().backend_dropped);
    assert!(!m.borrow().regions[0].1.borrow().dropped);

    let (b, m) = gpu_model();
    let mut driver = Driver::initialize(b, 8).unwrap();
    m.borrow_mut().fail_notify = true;
    assert_eq!(driver.display_info(8), Err(Error::Backend));
    m.borrow_mut().fail_notify = false;
    assert_eq!(driver.display_info(8), Err(Error::Status));
    assert!(m.borrow().gpu_commands.is_empty());
}

#[test]
fn gpu_validates_configuration_generation_and_minimum_capability() {
    let (b, m) = gpu_model();
    m.borrow_mut().generation_unstable = true;
    assert!(matches!(Driver::initialize(b, 8), Err(Error::Config)));
    let (b, m) = gpu_model();
    write(&mut m.borrow_mut().cfg, 0x88 + 12, Width::U32, 15);
    assert!(matches!(Driver::initialize(b, 8), Err(Error::Capability)));
}

use aluminos_memory::DmaAddr;
use aluminos_scene::{Image, PixelFormat, SurfaceError, SurfacePool};
use aluminos_virtio::gpu::{Backing, MemoryEntry, Rect, ScanoutDevice, SurfaceTransport};

pub struct TestBacking {
    image: Image,
    entries: Vec<MemoryEntry>,
    model: std::rc::Rc<std::cell::RefCell<Model>>,
}
impl Drop for TestBacking {
    fn drop(&mut self) {
        self.model.borrow_mut().gpu_backing_drops += 1;
    }
}
impl Backing for TestBacking {
    fn image(&self) -> &Image {
        &self.image
    }
    fn entries(&self) -> &[MemoryEntry] {
        &self.entries
    }
    fn publish(&mut self) {
        self.model.borrow_mut().gpu_publications += 1;
    }
}
// Simulator-only mapping: these addresses name model storage, never real DMA.
unsafe impl SurfaceTransport for Backend {
    type Backing = TestBacking;
    fn map_image(&mut self, image: Image) -> Result<TestBacking, Error> {
        self.0.borrow_mut().gpu_image_pointer = image.bytes().as_ptr() as usize;
        // Model the host reading guest RAM. This is simulator storage, not a
        // copy performed by the production driver or part of its copy counter.
        self.0.borrow_mut().gpu_dma_bytes = image.bytes().to_vec();
        let fragments=self.0.borrow().gpu_map_fragments.clone()
            .unwrap_or_else(||vec![(0x100000,image.bytes().len() as u32)]);
        let entries=fragments.into_iter().map(|(address,length)|MemoryEntry {
            address: unsafe { DmaAddr::from_admitted_mapping(address) },length,
        }).collect();
        Ok(TestBacking {
            image,
            entries,
            model: self.0.clone(),
        })
    }
}

#[test]
fn backing_is_original_image_and_excludes_writers_until_retirement() {
    let (b, m) = gpu_model();
    let mut device = ScanoutDevice::new(Driver::initialize(b, 8).unwrap(), 0).unwrap();
    let mut pool = SurfacePool::new(2);
    let surface = pool
        .create(16, 8, 64, PixelFormat::Bgra8Premultiplied)
        .unwrap();
    let image = pool.image(surface).unwrap();
    let pointer = image.bytes().as_ptr() as usize;
    let resource = device.attach(image, 8).unwrap();
    assert_eq!(m.borrow().gpu_image_pointer, pointer);
    assert!(matches!(
        pool.begin_write(surface),
        Err(SurfaceError::RetainedReaders)
    ));
    device
        .present(
            resource,
            &[Rect {
                x: 0,
                y: 0,
                width: 16,
                height: 8,
            }],
            8,
        )
        .unwrap();
    device
        .present(
            resource,
            &[Rect {
                x: 3,
                y: 2,
                width: 4,
                height: 1,
            }],
            8,
        )
        .unwrap();
    let mref = m.borrow();
    let transfers: Vec<_> = mref
        .gpu_payloads
        .iter()
        .filter(|(k, _)| *k == 0x105)
        .collect();
    assert_eq!(transfers[1].1, [3, 2, 4, 1, 140, 0, 1, 0]);
    assert_eq!(mref.gpu_publications, 2);
    drop(mref);
    assert!(matches!(
        pool.begin_write(surface),
        Err(SurfaceError::RetainedReaders)
    ));
    device.retire(resource, 8).unwrap();
    assert_eq!(m.borrow().gpu_backing_drops, 1);
    assert_eq!(
        pool.begin_write(surface).unwrap().bytes().as_ptr() as usize,
        pointer
    );
}

#[test]
fn failed_flush_quarantines_image_even_after_driver_drop() {
    let (b, m) = gpu_model();
    let mut device = ScanoutDevice::new(Driver::initialize(b, 8).unwrap(), 0).unwrap();
    let mut pool = SurfacePool::new(1);
    let surface = pool
        .create(16, 8, 64, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    let resource = device.attach(pool.image(surface).unwrap(), 8).unwrap();
    m.borrow_mut().gpu_fail_command = Some(0x104);
    assert!(
        device
            .present(
                resource,
                &[Rect {
                    x: 0,
                    y: 0,
                    width: 16,
                    height: 8
                }],
                8
            )
            .is_err()
    );
    drop(device);
    assert_eq!(m.borrow().gpu_backing_drops, 0);
    assert!(matches!(
        pool.begin_write(surface),
        Err(SurfaceError::RetainedReaders)
    ));
}

#[test]
fn invalid_damage_never_partially_transfers_and_first_frame_must_be_complete() {
    let (b, m) = gpu_model();
    let mut device = ScanoutDevice::new(Driver::initialize(b, 8).unwrap(), 0).unwrap();
    let mut pool = SurfacePool::new(1);
    let surface = pool
        .create(16, 8, 64, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    let resource = device.attach(pool.image(surface).unwrap(), 8).unwrap();
    let full = Rect {
        x: 0,
        y: 0,
        width: 16,
        height: 8,
    };
    let partial = Rect {
        x: 1,
        y: 1,
        width: 2,
        height: 2,
    };
    let before = m.borrow().gpu_commands.len();
    assert_eq!(device.present(resource, &[partial], 8), Err(Error::Bounds));
    for bad in [
        Rect {
            x: u32::MAX,
            ..partial
        },
        Rect {
            width: 0,
            ..partial
        },
        Rect { y: 8, ..partial },
    ] {
        assert_eq!(
            device.present(resource, &[full, bad], 8),
            Err(Error::Bounds)
        );
    }
    assert_eq!(m.borrow().gpu_commands.len(), before);
    assert_eq!(m.borrow().gpu_publications, 0);
    device.present(resource, &[full], 8).unwrap();
    let before = m.borrow().gpu_commands.len();
    device.present(resource, &[], 8).unwrap();
    assert_eq!(m.borrow().gpu_commands.len(), before);
}

#[test]
fn every_resource_command_failure_preserves_the_backing_lease() {
    for command in [0x101, 0x106, 0x105, 0x103, 0x104, 0x107, 0x102] {
        let (b, m) = gpu_model();
        let mut device = ScanoutDevice::new(Driver::initialize(b, 8).unwrap(), 0).unwrap();
        let mut pool = SurfacePool::new(1);
        let surface = pool
            .create(16, 8, 64, PixelFormat::Rgba8Premultiplied)
            .unwrap();
        m.borrow_mut().gpu_fail_command = Some(command);
        let attached = device.attach(pool.image(surface).unwrap(), 8);
        if let Ok(resource) = attached {
            let present = device.present(
                resource,
                &[Rect {
                    x: 0,
                    y: 0,
                    width: 16,
                    height: 8,
                }],
                8,
            );
            if present.is_ok() {
                assert!(device.retire(resource, 8).is_err());
            }
        }
        assert!(m.borrow().gpu_commands.contains(&command));
        drop(device);
        assert_eq!(m.borrow().gpu_backing_drops, 0, "command {command:x}");
        assert!(matches!(
            pool.begin_write(surface),
            Err(SurfaceError::RetainedReaders)
        ));
    }
}

#[test]
fn common_display_reuses_host_resource_and_releases_surface_after_flush() {
    use aluminos_display::Display;
    use aluminos_virtio::gpu::RetainedDisplay;
    let (b, m) = gpu_model();
    let device = ScanoutDevice::new(Driver::initialize(b, 8).unwrap(), 0).unwrap();
    let mut display = RetainedDisplay::new(device, 16, 8, 8).unwrap();
    let mut pool = SurfacePool::new(1);
    let surface = pool.create(16, 8, 64, PixelFormat::Rgba8Premultiplied).unwrap();
    let full = Rect { x: 0, y: 0, width: 16, height: 8 };
    assert_eq!(display.present_image(pool.image(surface).unwrap(), &[full]).unwrap().copied_bytes, 0);
    pool.begin_write(surface).unwrap().bytes_mut()[0..4].copy_from_slice(&[1, 2, 3, 255]);
    pool.finish_write(surface).unwrap();
    let damage = Rect { x: 0, y: 0, width: 1, height: 1 };
    assert_eq!(display.present_image(pool.image(surface).unwrap(), &[damage]).unwrap().copied_bytes, 0);
    assert!(pool.begin_write(surface).is_ok());
    let state = m.borrow();
    assert_eq!(state.gpu_commands, [0x101, 0x106, 0x105, 0x103, 0x104, 0x107, 0x106, 0x105, 0x104, 0x107]);
    let transfers: Vec<_> = state.gpu_payloads.iter().filter(|(kind, _)| *kind == 0x105).collect();
    assert_eq!(transfers[1].1[..4], [0, 0, 1, 1]);
}

struct RamfbModel(std::rc::Rc<std::cell::RefCell<Vec<u32>>>);
impl aluminos_display::Framebuffer for RamfbModel {
    fn info(&self) -> aluminos_display::DisplayInfo {
        aluminos_display::DisplayInfo::packed_rgba(2, 2).unwrap()
    }
    fn cache_policy(&self) -> aluminos_display::CachePolicy { aluminos_display::CachePolicy::WriteBack }
    fn write_word(&mut self, offset: usize, word: u32) -> Result<(), aluminos_display::Error> {
        if offset % 4 != 0 { return Err(aluminos_display::Error::OutsideFramebuffer); }
        *self.0.borrow_mut().get_mut(offset / 4).ok_or(aluminos_display::Error::OutsideFramebuffer)? = word;
        Ok(())
    }
    fn complete(&mut self) -> Result<(), aluminos_display::Error> { Ok(()) }
}

fn display_conformance(display: &mut dyn aluminos_display::Display, format: PixelFormat,
    copy_per_pixel: u64, mut inspect: impl FnMut(&[u32]),
) {
    use aluminos_display::Error as E;
    let full = Rect { x: 0, y: 0, width: 2, height: 2 };
    let mut frame = aluminos_scene::Frame::new_with_format(2, 2, 8, format).unwrap();
    for pixel in frame.bytes_mut().chunks_exact_mut(4) { pixel.copy_from_slice(&[10, 20, 30, 255]); }
    let image = frame.freeze().unwrap();
    let lease = image.clone();
    assert_eq!(display.present_image(image, &[full]).unwrap().copied_bytes, 4 * copy_per_pixel);
    let initial = if format == PixelFormat::Rgba8Premultiplied { 0x1e140a } else { 0x0a141e };
    inspect(&[initial; 4]);
    let mut frame = lease.try_into_frame().expect("completed display must release guest reader");
    // Change every source pixel, but damage only one. Undamaged output must remain.
    for pixel in frame.bytes_mut().chunks_exact_mut(4) { pixel.copy_from_slice(&[3, 2, 1, 255]); }
    let image = frame.freeze().unwrap();
    let damage = Rect { x: 1, y: 1, width: 1, height: 1 };
    assert_eq!(display.present_image(image.clone(), &[damage]).unwrap().copied_bytes, copy_per_pixel);
    let changed = if format == PixelFormat::Rgba8Premultiplied { 0x010203 } else { 0x030201 };
    inspect(&[initial, initial, initial, changed]);
    assert_eq!(display.present_image(image.clone(), &[damage, Rect { x: 2, ..damage }]), Err(E::InvalidFrame));
    inspect(&[initial, initial, initial, changed]);
    assert_eq!(display.present_image(image, &[]).unwrap().copied_bytes, 0);
    inspect(&[initial, initial, initial, changed]);
    // Both public entry points accept visible rows with arbitrary byte padding.
    // Padding is not a pixel and must neither be copied nor validated as one.
    for stride in [8,12,13] {
        let mut frame=aluminos_scene::Frame::new_with_format(2,2,stride,format).unwrap();
        frame.bytes_mut().fill(0xee);
        for y in 0..2 {for x in 0..2 {
            let at=y*stride+x*4;frame.bytes_mut()[at..at+4].copy_from_slice(&[10,20,30,255]);
        }}
        display.present(&frame).unwrap();
        inspect(&[initial;4]);
        let image=frame.freeze().unwrap();let lease=image.clone();
        let copied=if stride==8 {4*copy_per_pixel} else {16};
        assert_eq!(display.present_image(image,&[full]).unwrap().copied_bytes,copied);
        inspect(&[initial;4]);
        let mut next=lease.try_into_frame().expect("padded source reader released");
        for y in 0..2 {for x in 0..2 {
            let at=y*stride+x*4;next.bytes_mut()[at..at+4].copy_from_slice(&[3,2,1,255]);
        }}
        let next=next.freeze().unwrap();
        assert_eq!(display.present_image(next.clone(),&[damage]).unwrap().copied_bytes,
            if stride==8 {copy_per_pixel} else {4});
        inspect(&[initial,initial,initial,changed]);
        assert_eq!(display.present_image(next.clone(),&[Rect{x:2,..damage}]),Err(E::InvalidFrame));
        assert_eq!(display.present_image(next,&[]).unwrap().copied_bytes,0);
        inspect(&[initial,initial,initial,changed]);
    }
    let mut parent=aluminos_scene::Frame::new_with_format(3,3,13,format).unwrap();
    for y in 0..3 {for x in 0..3 {
        let at=y*13+x*4;parent.bytes_mut()[at..at+4].copy_from_slice(&[10,20,30,255]);
    }}
    let cropped=parent.freeze().unwrap().region(1,1,2,2).unwrap();
    assert_eq!(cropped.bytes().len(),21); // no final-row trailing padding
    assert_eq!(display.present_image(cropped,&[full]).unwrap().copied_bytes,16);
    inspect(&[initial;4]);
}

#[test]
fn shared_display_conformance_runs_on_ramfb_and_virtio_gpu() {
    for format in [PixelFormat::Rgba8Premultiplied, PixelFormat::Bgra8Premultiplied] {
        let pixels = std::rc::Rc::new(std::cell::RefCell::new(vec![0; 4]));
        let mut ramfb = RamfbModel(pixels.clone());
        display_conformance(&mut ramfb, format, 4, |expected| assert_eq!(&*pixels.borrow(), expected));
        let (b, m) = gpu_model();
        let device = ScanoutDevice::new(Driver::initialize(b, 8).unwrap(), 0).unwrap();
        let mut gpu = aluminos_virtio::gpu::RetainedDisplay::new(device, 2, 2, 8).unwrap();
        display_conformance(&mut gpu, format, 0, |expected| {
            let state = m.borrow();
            let actual: Vec<u32> = state.gpu_pixels.chunks_exact(4).map(|p| {
                let (r, b) = if state.gpu_format == 67 { (p[0], p[2]) } else { (p[2], p[0]) };
                u32::from(r) | (u32::from(p[1]) << 8) | (u32::from(b) << 16)
            }).collect();
            assert_eq!(actual, expected);
        });
    }
}

#[test]
fn chrome_damage_uses_browser_pages_after_fenced_flush_without_pixel_copy() {
    use aluminos_display::Display;
    use aluminos_scene::{Color, Content, CpuRenderer, Node, Scene};
    let (b, m) = gpu_model();
    let device = ScanoutDevice::new(Driver::initialize(b, 8).unwrap(), 0).unwrap();
    let mut display = aluminos_virtio::gpu::RetainedDisplay::new(device, 2, 2, 8).unwrap();
    let mut pool = SurfacePool::new(1);
    let id = pool.create(2, 2, 8, PixelFormat::Bgra8Premultiplied).unwrap();
    let frame = pool.begin_write(id).unwrap();
    for p in frame.bytes_mut().chunks_exact_mut(4) { p.copy_from_slice(&[80, 60, 40, 255]); }
    pool.finish_write(id).unwrap();
    let pointer = pool.image(id).unwrap().bytes().as_ptr() as usize;
    assert_eq!(display.present_image(pool.image(id).unwrap(), &[Rect { x: 0, y: 0, width: 2, height: 2 }]).unwrap().copied_bytes, 0);
    let mut chrome = Scene::new();
    chrome.insert(None, Node { content: Content::Solid { width: 2, height: 1,
        color: Color::rgba(200, 40, 20, 128) }, ..Node::group() }).unwrap();
    let frame = pool.begin_write(id).unwrap();
    CpuRenderer.composite_damage(&chrome, frame, &[aluminos_scene::Rect { x: 0, y: 0, width: 2, height: 1 }]).unwrap();
    pool.finish_write(id).unwrap();
    assert_eq!(display.present_image(pool.image(id).unwrap(), &[Rect { x: 0, y: 0, width: 2, height: 1 }]).unwrap().copied_bytes, 0);
    assert_eq!(m.borrow().gpu_image_pointer, pointer);
    assert_eq!(m.borrow().gpu_pixels, [50, 50, 120, 255, 50, 50, 120, 255, 80, 60, 40, 255, 80, 60, 40, 255]);
    assert!(pool.begin_write(id).is_ok());
}

#[test]
fn cursor_upload_is_fenced_but_cursor_updates_never_touch_scanout_or_guest_pixels() {
    use aluminos_display::Display;
    for response_bytes in [0, 24] {
        let (b,m) = gpu_model();
        m.borrow_mut().gpu_cursor_response_bytes = response_bytes;
        let device = ScanoutDevice::new(Driver::initialize(b,8).unwrap(),0).unwrap();
        let mut display = aluminos_virtio::gpu::RetainedDisplay::new(device,1024,768,8).unwrap();
        assert!(display.cursor_plane());
        let mut pool = SurfacePool::new(1);
        let id = pool.create(64,64,256,PixelFormat::Bgra8Premultiplied).unwrap();
        display.install_cursor(pool.image(id).unwrap(),0,0).unwrap();
        // Only the fenced upload/detach releases this reader; cursorq does not.
        assert!(pool.begin_write(id).is_ok());
        display.move_cursor(Some((12,34))).unwrap();
        display.move_cursor(Some((15,36))).unwrap();
        display.move_cursor(Some((15,36))).unwrap(); // no redundant command
        display.move_cursor(None).unwrap();
        assert_eq!(m.borrow().gpu_commands, [0x101,0x106,0x105,0x107,0x300,0x301,0x300]);
        assert_eq!(m.borrow().gpu_payloads[4].1, [0,12,34,0,1,0,0,0]);
        assert_eq!(m.borrow().gpu_payloads[6].1[4], 0);
        assert!(display.move_cursor(Some((1024,0))).is_err());
    }
}

#[test]
fn invalid_cursor_reply_poisoning_does_not_weaken_control_fences() {
    use aluminos_display::Display;
    let (b,m) = gpu_model();
    let device = ScanoutDevice::new(Driver::initialize(b,8).unwrap(),0).unwrap();
    let mut display = aluminos_virtio::gpu::RetainedDisplay::new(device,1024,768,8).unwrap();
    display.install_cursor(aluminos_scene::Frame::new(64,64,256).unwrap().freeze().unwrap(),0,0).unwrap();
    m.borrow_mut().gpu_cursor_response_bytes = 8;
    assert!(display.move_cursor(Some((1,1))).is_err());
    assert!(display.move_cursor(Some((2,2))).is_err());
}

#[test]
fn displays_scan_visible_viewport_from_oversized_original_backing() {
    use aluminos_display::Display;
    for format in [PixelFormat::Rgba8Premultiplied,PixelFormat::Bgra8Premultiplied] {
        let mut frame=aluminos_scene::Frame::new_with_format(3,3,12,format).unwrap();
        for (i,p) in frame.bytes_mut().chunks_exact_mut(4).enumerate() {p.copy_from_slice(&[i as u8,0,0,255]);}
        let image=frame.freeze().unwrap();let pointer=image.bytes().as_ptr() as usize;
        let full=Rect{x:0,y:0,width:2,height:2};
        let pixels=std::rc::Rc::new(std::cell::RefCell::new(vec![0;4]));
        let mut ramfb=RamfbModel(pixels.clone());
        assert_eq!(ramfb.present_image(image.clone(),&[full]).unwrap().copied_bytes,16);
        let shift=if format==PixelFormat::Rgba8Premultiplied {0} else {16};
        assert_eq!(*pixels.borrow(),vec![0,1<<shift,3<<shift,4<<shift]);
        let (b,m)=gpu_model();
        let device=ScanoutDevice::new(Driver::initialize(b,8).unwrap(),0).unwrap();
        let mut gpu=aluminos_virtio::gpu::RetainedDisplay::new(device,2,2,8).unwrap();
        assert_eq!(gpu.present_image(image.clone(),&[full]).unwrap().copied_bytes,0);
        assert_eq!(m.borrow().gpu_image_pointer,pointer);
        let state=m.borrow();
        assert_eq!(&state.gpu_payloads.iter().find(|(c,_)|*c==0x103).unwrap().1[..4],&[0,0,2,2]);
        assert_eq!(state.gpu_pixels[12],3);assert_eq!(state.gpu_pixels[16],4);
        assert_eq!(state.gpu_pixels[8..12],[0;4]);
        drop(state);
        assert!(image.try_into_frame().is_ok());
    }
}

#[test]
fn backing_payload_compacts_only_adjacent_certified_ranges() {
    for (fragments,expected) in [
        (vec![(0x100003,4093),(0x101000,4096),(0x102000,3)],vec![1,1,0x100003,0,8192,0]),
        (vec![(0x100000,4096),(0x200000,4096)],vec![1,2,0x100000,0,4096,0,0x200000,0,4096,0]),
        (vec![(0x200000,4096),(0x100000,4096)],vec![1,2,0x200000,0,4096,0,0x100000,0,4096,0]),
    ] {
        let (b,m)=gpu_model();m.borrow_mut().gpu_map_fragments=Some(fragments);
        let mut device=ScanoutDevice::new(Driver::initialize(b,8).unwrap(),0).unwrap();
        let mut pool=SurfacePool::new(1);
        let id=pool.create(64,32,256,PixelFormat::Bgra8Premultiplied).unwrap();
        let image=pool.image(id).unwrap();let pointer=image.bytes().as_ptr() as usize;
        let resource=device.attach(image,8).unwrap();
        assert_eq!(m.borrow().gpu_image_pointer,pointer);
        assert_eq!(m.borrow().gpu_payloads.iter().find(|(kind,_)|*kind==0x106).unwrap().1,expected);
        assert_eq!(pool.begin_write(id).unwrap_err(),SurfaceError::RetainedReaders);
        device.retire(resource,8).unwrap();assert!(pool.begin_write(id).is_ok());
    }
}

#[test]
fn backing_command_limit_applies_to_compacted_ranges() {
    let limit=(32768-32)/16;
    for (count,adjacent,accepted) in [(4097,true,true),(limit,false,true),(limit+1,false,false)] {
        let (b,m)=gpu_model();
        m.borrow_mut().gpu_map_fragments=Some((0..count).map(|i|
            (0x100000+i as u64*if adjacent {4} else {8},4)).collect());
        let mut device=ScanoutDevice::new(Driver::initialize(b,8).unwrap(),0).unwrap();
        let image=aluminos_scene::Frame::new(count as u32,1,count*4).unwrap().freeze().unwrap();
        let result=device.attach(image,8);
        assert_eq!(result.is_ok(),accepted,"count={count} adjacent={adjacent}");
        if accepted {
            let state=m.borrow();
            let payload=&state.gpu_payloads.iter().find(|(kind,_)|*kind==0x106).unwrap().1;
            assert_eq!(payload[1],if adjacent {1} else {count as u32});
            assert_eq!(payload.len(),2+payload[1] as usize*4);
            drop(state);
            device.retire(result.unwrap(),8).unwrap();
        } else {
            assert!(m.borrow().gpu_commands.is_empty());
            assert_eq!(m.borrow().gpu_backing_drops,1);
        }
    }
}

#[test]
fn display_event_resize_requires_full_repaint_and_acknowledges_only_display() {
    use aluminos_virtio::gpu::RetainedDisplay;
    use aluminos_display::Display;
    let (b,m)=gpu_model();
    m.borrow_mut().gpu_mode=(2,2);
    let driver=Driver::initialize(b,8).unwrap();
    let device=ScanoutDevice::new(driver,0).unwrap();
    let mut display=RetainedDisplay::new(device,2,2,8).unwrap();
    assert_eq!(display.poll_mode_change().unwrap(),None);
    m.borrow_mut().gpu_mode=(4,3);
    m.borrow_mut().gpu_events=0x81;
    let mode=display.poll_mode_change().unwrap().unwrap();
    assert_eq!((mode.width(),mode.height()),(4,3));
    assert_eq!(m.borrow().gpu_events,0x80);
    assert_eq!(display.info(),mode);
    assert_eq!(display.poll_mode_change().unwrap(),None);
    let image=aluminos_scene::Frame::new(4,3,16).unwrap().freeze().unwrap();
    assert!(display.present_image(image.clone(),&[Rect{x:0,y:0,width:1,height:1}]).is_err());
    display.present_image(image,&[Rect{x:0,y:0,width:4,height:3}]).unwrap();
    m.borrow_mut().gpu_events=1;
    assert_eq!(display.poll_mode_change().unwrap(),None);
}

#[test]
fn initial_preferred_mode_is_discovered_without_a_display_event() {
    use aluminos_display::Display;
    use aluminos_virtio::gpu::RetainedDisplay;
    let (backend, model) = gpu_model();
    model.borrow_mut().gpu_mode = (1920,1080);
    model.borrow_mut().gpu_events = 0x80;
    let device = ScanoutDevice::new(Driver::initialize(backend,8).unwrap(),0).unwrap();
    let mut display = RetainedDisplay::new(device,1024,768,8).unwrap();
    let mode = display.poll_mode_change().unwrap().expect("initial GPU preference");
    assert_eq!((mode.width(),mode.height()),(1920,1080));
    assert_eq!(display.info(),mode);
    assert_eq!(model.borrow().gpu_events,0x80);
    let commands = model.borrow().gpu_commands.len();
    assert_eq!(display.poll_mode_change().unwrap(),None);
    assert_eq!(model.borrow().gpu_commands.len(),commands,"no repeated initial query");
}

#[test]
fn initially_disabled_output_keeps_boot_geometry_then_reconnects() {
    use aluminos_display::Display;
    use aluminos_virtio::gpu::RetainedDisplay;
    let (backend, model) = gpu_model();
    model.borrow_mut().gpu_enabled = false;
    let device = ScanoutDevice::new(Driver::initialize(backend,8).unwrap(),0).unwrap();
    let mut display = RetainedDisplay::new(device,1024,768,8).unwrap();
    let boot = display.info();
    assert_eq!(display.poll_mode_change().unwrap(),None);
    assert_eq!(display.info(),boot);
    model.borrow_mut().gpu_enabled = true;
    model.borrow_mut().gpu_events = 1;
    assert_eq!(display.poll_mode_change().unwrap(),Some(boot));
}

#[test]
fn reconnect_same_mode_reports_generation_and_requires_full_repaint() {
    use aluminos_display::Display;
    use aluminos_virtio::gpu::RetainedDisplay;
    let (backend, model) = gpu_model();
    let device = ScanoutDevice::new(Driver::initialize(backend, 8).unwrap(), 0).unwrap();
    let mut display = RetainedDisplay::new(device, 4, 3, 8).unwrap();
    let image = aluminos_scene::Frame::new(4, 3, 16).unwrap().freeze().unwrap();
    let full = Rect { x: 0, y: 0, width: 4, height: 3 };
    display.present_image(image.clone(), &[full]).unwrap();
    let old_info = display.info();
    {
        let mut state = model.borrow_mut();
        state.gpu_mode = (4, 3);
        state.gpu_enabled = false;
        state.gpu_events = 0x81;
    }
    assert_eq!(display.poll_mode_change().unwrap(), None);
    assert_eq!(display.info(), old_info);
    assert_eq!(model.borrow().gpu_events, 0x80);
    {
        let mut state = model.borrow_mut();
        state.gpu_enabled = true;
        state.gpu_events |= 1;
    }
    assert_eq!(display.poll_mode_change().unwrap(), Some(old_info));
    assert_eq!(display.poll_mode_change().unwrap(), None);
    let commands = model.borrow().gpu_commands.len();
    assert!(display.present_image(image.clone(), &[Rect { x: 0, y: 0, width: 1, height: 1 }]).is_err());
    assert_eq!(model.borrow().gpu_commands.len(), commands);
    display.present_image(image, &[full]).unwrap();
    let state = model.borrow();
    assert!(state.gpu_commands[commands..].contains(&0x103), "rebind scanout after reconnect");
}

#[test]
fn display_event_failure_is_sticky_and_keeps_backing() {
    let (b,m)=gpu_model();
    let mut driver=Driver::initialize(b,8).unwrap();
    m.borrow_mut().gpu_events=1;
    m.borrow_mut().gpu_fault=2;
    assert_eq!(driver.poll_display_change(8),Err(Error::Config));
    assert_eq!(driver.poll_display_change(8),Err(Error::Status));
    assert!(!m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_,s)|!s.borrow().dropped));
}

#[test]
fn adjacent_damage_strips_use_one_transfer_and_flush_without_extra_pixels() {
    let (b,m)=gpu_model();
    let mut device=ScanoutDevice::new(Driver::initialize(b,8).unwrap(),0).unwrap();
    let image=aluminos_scene::Frame::new(16,8,64).unwrap().freeze().unwrap();
    let id=device.attach(image,8).unwrap();
    device.present(id,&[Rect{x:0,y:0,width:16,height:8}],8).unwrap();
    m.borrow_mut().gpu_commands.clear();
    let strips:Vec<_>=(0..8).map(|x|Rect{x:x*2,y:2,width:2,height:3}).collect();
    device.present(id,&strips,8).unwrap();
    assert_eq!(m.borrow().gpu_commands,[0x105,0x104]);
    let model=m.borrow();
    let (_,payload)=model.gpu_payloads.iter().rev().find(|(kind,_)|*kind==0x105).unwrap();
    assert_eq!(&payload[..4],&[0,2,16,3]);
    assert_eq!(payload[4],128);
}

#[test]
fn strip_compaction_preserves_pixels_outside_exact_damage_union() {
    use aluminos_display::Display;
    use aluminos_virtio::gpu::RetainedDisplay;
    let rect = |x, y, width, height| Rect { x, y, width, height };
    for (damage, transfers) in [
        (vec![rect(1, 1, 2, 2), rect(3, 1, 2, 2)], 1),
        (vec![rect(1, 1, 2, 2), rect(1, 3, 2, 2)], 1),
        (vec![rect(1, 1, 2, 2), rect(4, 1, 2, 2)], 2),
        (vec![rect(1, 1, 2, 2), rect(3, 3, 2, 2)], 2),
        (vec![rect(3, 1, 2, 2), rect(1, 1, 2, 2)], 2),
        (vec![rect(1, 1, 3, 2), rect(2, 1, 3, 2)], 2),
    ] {
        let (backend, model) = gpu_model();
        let device = ScanoutDevice::new(Driver::initialize(backend, 8).unwrap(), 0).unwrap();
        let mut display = RetainedDisplay::new(device, 8, 8, 8).unwrap();
        let mut initial = aluminos_scene::Frame::new(8, 8, 32).unwrap();
        for pixel in initial.bytes_mut().chunks_exact_mut(4) { pixel.copy_from_slice(&[5, 10, 15, 255]); }
        display.present_image(initial.freeze().unwrap(), &[rect(0, 0, 8, 8)]).unwrap();
        model.borrow_mut().gpu_commands.clear();
        // Every source pixel changes; only the requested union may reach scanout.
        let mut next = aluminos_scene::Frame::new(8, 8, 32).unwrap();
        for pixel in next.bytes_mut().chunks_exact_mut(4) { pixel.copy_from_slice(&[80, 90, 100, 255]); }
        display.present_image(next.freeze().unwrap(), &damage).unwrap();
        let state = model.borrow();
        assert_eq!(state.gpu_commands.iter().filter(|&&kind| kind == 0x105).count(), transfers, "{damage:?}");
        assert_eq!(state.gpu_commands.iter().filter(|&&kind| kind == 0x104).count(), transfers, "{damage:?}");
        for y in 0..8 {
            for x in 0..8 {
                let changed = damage.iter().any(|r| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height);
                let expected = if changed { [80, 90, 100, 255] } else { [5, 10, 15, 255] };
                let offset = (y * 8 + x) as usize * 4;
                assert_eq!(&state.gpu_pixels[offset..offset + 4], &expected, "{damage:?} at {x},{y}");
            }
        }
    }
}
