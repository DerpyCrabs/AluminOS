//! Desktop-space monitor geometry. No framebuffer spanning the layout is owned.
use alloc::vec::Vec;
use aluminos_scene::{Error,Point,Rect};
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Layout {outputs:Vec<Rect>,width:u32,height:u32}
impl Layout {
    pub fn new(outputs:&[Rect])->Result<Self,Error> {
        if outputs.is_empty() {return Err(Error::InvalidFrame);}
        let mut width=0;let mut height=0;
        for (i,r) in outputs.iter().enumerate() {
            if r.x<0 || r.y<0 || r.width==0 || r.height==0 {return Err(Error::InvalidFrame);}
            let right=i64::from(r.x)+i64::from(r.width);let bottom=i64::from(r.y)+i64::from(r.height);
            if right>i64::from(i32::MAX) || bottom>i64::from(i32::MAX) {return Err(Error::InvalidFrame);}
            if outputs[..i].iter().any(|p|i64::from(p.x)<right && i64::from(p.y)<bottom
                && i64::from(p.x)+i64::from(p.width)>i64::from(r.x) && i64::from(p.y)+i64::from(p.height)>i64::from(r.y)) {return Err(Error::InvalidFrame);}
            width=width.max(right as u32);height=height.max(bottom as u32);
        }
        let mut owned=Vec::new();owned.try_reserve_exact(outputs.len()).map_err(|_|Error::NoSpace)?;owned.extend_from_slice(outputs);
        Ok(Self{outputs:owned,width,height})
    }
    pub fn outputs(&self)->&[Rect] {&self.outputs}
    pub fn extent(&self)->(u32,u32) {(self.width,self.height)}
    /// Nearest actual display pixel. Stable output order breaks equidistant ties.
    /// This prevents pointer capture and clicks from falling into layout holes.
    pub fn nearest(&self,point:Point)->(usize,Point) {
        self.outputs.iter().enumerate().map(|(index,r)| {
            let p=Point{x:point.x.clamp(r.x,r.x+r.width as i32-1),y:point.y.clamp(r.y,r.y+r.height as i32-1)};
            let dx=i128::from(point.x)-i128::from(p.x);let dy=i128::from(point.y)-i128::from(p.y);
            (dx*dx+dy*dy,index,p)
        }).min_by_key(|(distance,index,_)|(*distance,*index)).map(|(_,index,p)|(index,p)).expect("validated output layout")
    }
}
