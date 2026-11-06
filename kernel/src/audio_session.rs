//! Non-reused stream authority, independent of scheduler and device mechanics.
pub struct Session {next:u64,active:Option<(u64,u64)>}
impl Default for Session {fn default()->Self {Self::new()}}
impl Session {
    pub const fn new()->Self {Self{next:1,active:None}}
    pub fn open(&mut self,owner:u64)->Option<u64>{
        if owner==0 || self.active.is_some(){return None;}
        let token=self.next;let next=token.checked_add(1)?;
        if token==0{return None;}
        self.next=next;self.active=Some((owner,token));Some(token)
    }
    pub fn owns(&self,owner:u64,token:u64)->bool{token!=0 && self.active==Some((owner,token))}
    pub fn close(&mut self,owner:u64,token:u64)->bool{
        if !self.owns(owner,token){return false;}self.active=None;true
    }
    pub fn idle(&self)->bool{self.active.is_none()}
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_and_foreign_workers_cannot_submit_or_release(){
        let mut s=Session::default();assert_eq!(s.open(0),None);
        let first=s.open(4).unwrap();assert!(!s.idle());assert_eq!(s.open(5),None);
        assert!(!s.owns(5,first));assert!(!s.close(5,first));assert!(s.owns(4,first));
        assert!(s.close(4,first));assert!(s.idle());let second=s.open(4).unwrap();
        assert!(second>first);assert!(!s.owns(4,first));assert!(!s.close(4,first));assert!(s.owns(4,second));
    }
    #[test]
    fn token_exhaustion_never_reuses_authority(){
        let mut s=Session{next:u64::MAX,active:None};assert_eq!(s.open(1),None);assert!(s.idle());
        assert_eq!(s.open(1),None);
    }
}
