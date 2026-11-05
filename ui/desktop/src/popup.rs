//! Parent-relative transient surfaces. Pixels, hit extent and configure are
//! published together; no document geometry participates in placement.
use super::*;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum PopupParent { Desktop, Window(WindowId), Surface(u64) }
pub(super) struct Popup {
    view:u64, parent:PopupParent, anchor:Rect, bounds:Rect, node:NodeId,
    configure:u64, visible:bool, ready:bool,
}
impl Desktop {
    pub fn popup_views(&self)->impl Iterator<Item=u64>+'_ {self.popups.iter().map(|p|p.view)}
    pub fn popup_bounds(&self,view:u64)->Option<Rect> {self.popups.iter().find(|p|p.view==view).map(|p|p.bounds)}
    pub fn ready_popup(&mut self,view:u64)->bool {
        let Some(p)=self.popups.iter_mut().find(|p|p.view==view) else{return false;};p.ready=true;true
    }
    pub fn popup_capture_configure(&self,view:u64)->Option<u64> {self.popups.iter().find(|p|p.view==view).map(|p|if p.ready {p.configure}else{u64::MAX})}
    pub fn popup_configure(&self,view:u64)->Option<u64> {self.popups.iter().find(|p|p.view==view).map(|p|p.configure)}
    pub fn visible_popups(&self)->impl Iterator<Item=(u64,Rect)>+'_ {self.popups.iter().filter(|p|p.visible).map(|p|(p.view,p.bounds))}
    pub fn active_popup(&self)->Option<u64> {self.popups.iter().rev().find(|p|p.visible).map(|p|p.view)}
    pub fn popup_hit(&self,point:Point)->Option<u64> {self.popups.iter().rev().find(|p|p.visible && contains(p.bounds,point)).map(|p|p.view)}
    fn popup_parent_bounds(&self,parent:PopupParent)->Option<Rect> {match parent {
        PopupParent::Desktop=>Some(Rect{x:0,y:0,width:self.width,height:self.height}),
        PopupParent::Window(w)=>self.bounds(w),PopupParent::Surface(view)=>self.popup_bounds(view),
    }}
    fn place_popup(&self,parent:PopupParent,anchor:Rect,width:u32,height:u32)->Option<Rect> {
        let base=self.popup_parent_bounds(parent)?;
        let x=i64::from(base.x)+i64::from(anchor.x);
        let y=i64::from(base.y)+i64::from(anchor.y)+i64::from(anchor.height);
        let x=if x+i64::from(width)>i64::from(self.width) {match parent {PopupParent::Surface(_)=>i64::from(base.x)-i64::from(width),_=>x+i64::from(anchor.width)-i64::from(width)}}else{x};
        let y=if y+i64::from(height)>i64::from(self.height) {y-i64::from(anchor.height)-i64::from(height)}else{y};
        Some(Rect{x:x.clamp(0,i64::from(self.width.saturating_sub(width))) as i32,
            y:y.clamp(0,i64::from(self.height.saturating_sub(height))) as i32,width,height})
    }
    pub fn open_popup(&mut self,view:u64,parent:PopupParent,anchor:Rect,width:u32,height:u32,configure:u64)->Result<(),Error> {
        if view==0 || self.popup_bounds(view).is_some() || width==0 || height==0 || width>self.width || height>self.height {return Err(Error::InvalidNode);}
        let bounds=self.place_popup(parent,anchor,width,height).ok_or(Error::InvalidNode)?;
        self.popups.try_reserve(1).map_err(|_|Error::NoSpace)?;
        // New root replaces the old grab; a child replaces only later children.
        let keep=match parent {PopupParent::Desktop|PopupParent::Window(_)=>0,PopupParent::Surface(id)=>self.popups.iter().position(|p|p.view==id).ok_or(Error::InvalidNode)?+1};
        let node=self.scene.insert(None,Node::group())?;
        if let Err(error)=self.dismiss_popup_from(keep) {self.scene.remove(node)?;return Err(error);}
        self.popups.push(Popup{view,parent,anchor,bounds,node,configure,visible:false,ready:false});
        self.scene.raise(self.cursor)?;Ok(())
    }
    pub fn publish_popup(&mut self,view:u64,configure:u64,image:impl Into<super::Surface>)->Result<bool,Error> {
        let image=image.into();
        let Some(index)=self.popups.iter().position(|p|p.view==view && p.configure==configure && p.ready) else{return Ok(false);};
        let p=&self.popups[index];
        if (image.width(),image.height())!=(p.bounds.width,p.bounds.height) {return Ok(false);}
        let bounds=p.bounds;let node=p.node;
        self.reserve_damage(bounds)?;
        self.scene.update(node,Node{position:Point{x:bounds.x,y:bounds.y},clip:None,content:image.content()})?;
        self.popups[index].visible=true;self.raise_popups()?;self.invalidate(bounds);Ok(true)
    }
    pub fn dismiss_popup(&mut self,view:u64)->Result<bool,Error> {
        let Some(index)=self.popups.iter().position(|p|p.view==view) else{return Ok(false);};
        self.dismiss_popup_from(index)?;Ok(true)
    }
    pub fn dismiss_popups(&mut self)->Result<(),Error> {self.dismiss_popup_from(0)}
    fn dismiss_popup_from(&mut self,index:usize)->Result<(),Error> {
        let covered=self.popups[index..].iter().filter(|p|p.visible).all(|p|self.damage.iter().any(|r|
            r.x<=p.bounds.x && r.y<=p.bounds.y
            && i64::from(r.x)+i64::from(r.width)>=i64::from(p.bounds.x)+i64::from(p.bounds.width)
            && i64::from(r.y)+i64::from(r.height)>=i64::from(p.bounds.y)+i64::from(p.bounds.height)));
        let damage=if covered {None}else{self.prepare_damage(self.popups[index..].iter().filter(|p|p.visible).map(|p|p.bounds))?};
        while self.popups.len()>index {let p=self.popups.pop().unwrap();self.scene.remove(p.node)?;}
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    pub(super) fn raise_popups(&mut self)->Result<(),Error> {
        for popup in &self.popups {self.scene.raise(popup.node)?;}
        self.scene.raise(self.cursor)?;Ok(())
    }
    pub(super) fn sync_popups(&mut self)->Result<(),Error> {
        for index in 0..self.popups.len() {
            let p=&self.popups[index];
            if p.bounds.width>self.width || p.bounds.height>self.height {return self.dismiss_popup_from(index);}
            let Some(bounds)=self.place_popup(p.parent,p.anchor,p.bounds.width,p.bounds.height) else {return self.dismiss_popup_from(index);};
            if bounds==p.bounds {continue;}
            let (old,node,visible)=(p.bounds,p.node,p.visible);
            let mut value=self.scene.get(node)?.clone();value.position=Point{x:bounds.x,y:bounds.y};
            self.scene.update(node,value)?;self.popups[index].bounds=bounds;
            if visible {self.invalidate(old);self.invalidate(bounds);}
        }
        self.raise_popups()
    }
}
