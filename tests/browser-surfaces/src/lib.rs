extern crate alloc;
#[cfg(test)]
mod arch {
    pub mod runtime {
        pub fn with_local_interrupts_masked<T>(operation: impl FnOnce() -> T) -> T { operation() }
        pub fn current_cpu_index() -> Option<usize> {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            std::thread_local! { static CPU: usize = NEXT.fetch_add(1, Ordering::Relaxed); }
            Some(CPU.with(|cpu| *cpu))
        }
    }
}
#[cfg(test)]
#[path="../../../kernel/src/local_lock.rs"]
mod local_lock;
#[cfg(test)]
#[path="../../../kernel/src/native_surfaces.rs"]
mod surfaces;
#[cfg(test)]
mod tests {
    use super::surfaces::{Registry,Layout};
    #[test]
    fn stalled_writer_and_retained_front_do_not_block_another_window() {
        let pool=Registry::new();
        let front=pool.create(1,8,8,11).unwrap();
        pool.bind(front.handle,101,11).unwrap();
        pool.finish(front.handle,11).unwrap();
        let previous=pool.image(1,front.pixels as usize).unwrap();
        let front_address=previous.bytes().as_ptr();
        // Window 1 keeps showing its old frame while its other buffer remains
        // in Writing. No wait or global "all windows ready" barrier is needed.
        let unfinished=pool.create(1,8,8,11).unwrap();
        pool.bind(unfinished.handle,102,11).unwrap();
        assert!(pool.image(1,unfinished.pixels as usize).is_err());
        assert!(pool.begin(101,11).is_err());
        let peer=pool.create(2,8,8,22).unwrap();
        pool.bind(peer.handle,201,22).unwrap();
        pool.finish(peer.handle,22).unwrap();
        for _ in 0..32 {
            let reader=pool.image(2,peer.pixels as usize).unwrap();
            assert!(pool.begin(201,22).is_err());
            drop(reader);
            pool.begin(201,22).unwrap();
            pool.finish(peer.handle,22).unwrap();
            assert_eq!(previous.bytes().as_ptr(),front_address);
        }
        // Returning from raster/paint is not a buffer-release fence. The last
        // reader, including a cropped view, must actually retire before reuse.
        let cropped=previous.region(1,1,4,4).unwrap();
        drop(previous);
        assert!(pool.begin(101,11).is_err());
        drop(cropped);
        pool.begin(101,11).unwrap();
    }
    #[test]
    fn chrome_cache_obeys_reader_exclusion_and_foreign_stride() {
        for (x,width,expected) in [(0,64,true),(0,60,false),(4,60,false)] {
            let pool=Registry::new();
            let view=pool.create_in(1,width,32,Layout{width:64,height:40,x,y:4},7).unwrap();
            let address=view.pixels as usize;
            pool.bind(view.handle,123,7).unwrap();
            assert!(pool.chrome_current(1,address,9).is_err());
            pool.finish(view.handle,7).unwrap();
            assert!(!pool.chrome_current(1,address,9).unwrap());
            let retained=pool.scanout_image(1,address).unwrap();
            assert!(pool.edit(1,address,9,|_|panic!("reader admitted writer")).is_err());
            assert!(pool.begin(123,7).is_err());
            drop(retained);
            pool.edit(1,address,9,|_|Ok(())).unwrap();
            assert!(pool.chrome_current(1,address,9).unwrap());
            assert!(!pool.chrome_current(1,address,10).unwrap());
            pool.begin(123,7).unwrap();
            pool.finish(view.handle,7).unwrap();
            assert_eq!(pool.chrome_current(1,address,9).unwrap(),expected);
            pool.release(view.handle).unwrap();
            let replacement=pool.create_in(1,width,32,Layout{width:64,height:40,x,y:4},7).unwrap();
            pool.finish(replacement.handle,7).unwrap();
            assert!(!pool.chrome_current(1,replacement.pixels as usize,9).unwrap());
        }
    }
}
