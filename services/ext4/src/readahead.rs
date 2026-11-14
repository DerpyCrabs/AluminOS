//! Bounded per-open sequential detection. Like Linux readahead, a stream grows
//! its speculative window geometrically and loses that window on a seek.
//! All positions are logical bytes; the normal extent reader validates mappings.
#[derive(Clone,Copy,Default)]
pub(super) struct Sequential {end:Option<u64>,window:usize}
impl Sequential {
    pub fn admit(&mut self,offset:u64,length:usize,size:u64)->Option<(u64,usize)>{
        if length==0||offset>=size{return None}
        let end=offset.saturating_add(length as u64).min(size);
        self.window=if self.end==Some(offset){
            self.window.max(4096).saturating_mul(2).min(128*1024)
        }else if self.end.is_none()&&offset==0{4096}else{0};
        self.end=Some(end);
        let length=(size-end).min(self.window as u64) as usize;
        if length==0{None}else{Some((end,length))}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grows_caps_and_resets(){
        let mut s=Sequential::default();
        assert_eq!(s.admit(0,4096,1<<24),Some((4096,4096)));
        assert_eq!(s.admit(4096,4096,1<<24),Some((8192,8192)));
        for n in 2..32{s.admit(n*4096,4096,1<<24);}
        assert_eq!(s.window,128*1024);
        assert_eq!(s.admit(7,100,1<<24),None);
        assert_eq!(s.admit(107,100,1<<24),Some((207,8192)));
    }
    #[test]
    fn clamps_eof_and_ignores_empty(){
        let mut s=Sequential::default();
        assert_eq!(s.admit(0,4096,5000),Some((4096,904)));
        assert_eq!(s.admit(4096,904,5000),None);
        assert_eq!(s.admit(0,0,5000),None);
        assert_eq!(s.admit(u64::MAX,10,5000),None);
    }
}
