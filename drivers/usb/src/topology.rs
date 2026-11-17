//! xHCI route strings: a root port followed by at most five hub ports.
use crate::{Error,Result};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Route {root:u8,path:[u8;5],depth:u8}
impl Route {
    pub fn root(port:u8)->Result<Self> {
        if port==0 {return Err(Error::Bounds);}
        Ok(Self{root:port,path:[0;5],depth:0})
    }
    pub fn child(self,port:u8)->Result<Self> {
        if port==0 || port>15 || self.depth==5 {return Err(Error::Bounds);}
        let mut route=self;route.path[usize::from(route.depth)]=port;route.depth+=1;Ok(route)
    }
    pub fn root_port(self)->u8 {self.root}
    pub fn depth(self)->u8 {self.depth}
    pub fn port(self)->u8 {if self.depth==0 {self.root}else{self.path[usize::from(self.depth)-1]}}
    pub fn parent(self)->Option<Self> {
        if self.depth==0 {return None;}
        let mut route=self;route.depth-=1;route.path[usize::from(route.depth)]=0;Some(route)
    }
    pub fn string(self)->u32 {
        self.path.iter().enumerate().fold(0,|bits,(i,&port)|bits|(u32::from(port)<<(i*4)))
    }
    pub fn below(self,ancestor:Self)->bool {
        self.root==ancestor.root && self.depth>ancestor.depth
            && self.path[..usize::from(ancestor.depth)]==ancestor.path[..usize::from(ancestor.depth)]
    }
}
