extern crate alloc;
#[cfg(test)]
#[path="../../../kernel/src/native_surfaces.rs"]
mod surfaces;
#[cfg(test)]
mod tests {
    use super::surfaces::{Registry,Layout};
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
