//! Parent-relative transient surfaces. Pixels, hit extent and configure are
//! published together; no document geometry participates in placement.
use super::*;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum PopupParent { Desktop, Window(WindowId), Surface(u64) }
#[derive(Clone)]
pub(super) struct Popup {
    view:u64, parent:PopupParent, anchor:Rect, bounds:Rect, node:NodeId,
    requested_height: u32, presented_configure: u64, configure:u64, visible:bool, ready:bool, passive:bool, pointer_input:bool, blackout_output:Option<usize>,
}
impl Popup {
    pub(super) fn blackout_rect(&self) -> Option<Rect> {
        (self.visible && self.blackout_output.is_some()).then_some(self.bounds)
    }
}
impl Desktop {
    pub fn popup_views(&self)->impl Iterator<Item=u64>+'_ {self.popups.iter().map(|p|p.view)}
    pub fn menu_views(&self) -> impl DoubleEndedIterator<Item = u64> + '_ {
        self.popups.iter().filter(|p| !p.passive).map(|p| p.view)
    }
    pub fn popup_bounds(&self,view:u64)->Option<Rect> {self.popups.iter().find(|p|p.view==view).map(|p|p.bounds)}
    pub fn ready_popup(&mut self,view:u64)->bool {
        let Some(p)=self.popups.iter_mut().find(|p|p.view==view) else{return false;};p.ready=true;true
    }
    pub fn popup_capture_configure(&self,view:u64)->Option<u64> {self.popups.iter().find(|p|p.view==view).map(|p|if p.ready {p.configure}else{u64::MAX})}
    pub fn popup_configure(&self,view:u64)->Option<u64> {self.popups.iter().find(|p|p.view==view).map(|p|p.presented_configure)}
    pub fn request_popup_height(&mut self, view: u64, height: u32) -> Result<(), Error> {
        let popup = self.popups.iter_mut().find(|p| p.view == view).ok_or(Error::InvalidNode)?;
        if height == 0 || height > self.height || popup.passive { return Err(Error::InvalidNode); }
        if height != popup.requested_height {
            popup.configure = popup.configure.checked_add(1).filter(|g| *g != u64::MAX).ok_or(Error::NoSpace)?;
            popup.requested_height = height;
        }
        Ok(())
    }
    pub fn visible_popups(&self)->impl Iterator<Item=(u64,Rect)>+'_ {self.popups.iter().filter(|p|p.visible).map(|p|(p.view,p.bounds))}
    pub fn active_popup(&self)->Option<u64> {self.popups.iter().rev().find(|p|p.visible && !p.passive).map(|p|p.view)}
    pub fn popup_hit(&self,point:Point)->Option<u64> {[true,false].into_iter().find_map(|blackout|self.popups.iter().rev().find(|p|
        p.visible && p.pointer_input && p.blackout_output.is_some()==blackout && contains(p.bounds,point))).map(|p|p.view)}
    fn popup_parent_bounds(&self,parent:PopupParent)->Option<Rect> {match parent {
        PopupParent::Desktop=>Some(Rect{x:0,y:0,width:self.width,height:self.height}),
        PopupParent::Window(w)=>self.bounds(w),PopupParent::Surface(view)=>self.popup_bounds(view),
    }}
    fn place_popup(&self,parent:PopupParent,anchor:Rect,width:u32,height:u32)->Option<Rect> {
        let base=self.popup_parent_bounds(parent)?;
        let x=i64::from(base.x)+i64::from(anchor.x);
        let y=i64::from(base.y)+i64::from(anchor.y)+i64::from(anchor.height);
        let origin = Point { x: base.x.saturating_add(anchor.x), y: base.y.saturating_add(anchor.y) };
        let output = self.outputs.outputs()[self.outputs.nearest(origin).0];
        let left = i64::from(output.x);
        let top = i64::from(output.y);
        let right = left + i64::from(output.width);
        let bottom = top + i64::from(output.height);
        let width = width.min(output.width);
        let height = height.min(output.height);
        let width_i = i64::from(width);
        let height_i = i64::from(height);
        let x = if x + width_i > right {
            match parent { PopupParent::Surface(_) => i64::from(base.x) - width_i, _ => x + i64::from(anchor.width) - width_i }
        } else { x };
        let y = if y + height_i > bottom { y - i64::from(anchor.height) - height_i } else { y };
        Some(Rect { x: x.clamp(left, right - width_i) as i32, y: y.clamp(top, bottom - height_i) as i32, width, height })
    }
    pub fn open_popup(&mut self,view:u64,parent:PopupParent,anchor:Rect,width:u32,height:u32,configure:u64)->Result<(),Error> {
        self.insert_popup(view,parent,anchor,width,height,configure,false,true)
    }
    /// Non-grabbing desktop overlays leave the current menu and keyboard target intact.
    pub fn open_overlay(&mut self,view:u64,anchor:Rect,width:u32,height:u32,configure:u64,pointer_input:bool)->Result<(),Error> {
        self.insert_popup(view,PopupParent::Desktop,anchor,width,height,configure,true,pointer_input)
    }
    pub fn open_blackout(&mut self,view:u64,output:usize)->Result<(),Error> {
        let bounds=*self.outputs.outputs().get(output).ok_or(Error::InvalidNode)?;
        if self.popups.iter().any(|p|p.blackout_output==Some(output)) {return Err(Error::InvalidNode);}
        let anchor=Rect{x:bounds.x,y:bounds.y,width:0,height:0};
        self.open_overlay(view,anchor,bounds.width,bounds.height,1,true)?;
        self.popups.iter_mut().find(|p|p.view==view).unwrap().blackout_output=Some(output);
        Ok(())
    }
    fn insert_popup(&mut self,view:u64,parent:PopupParent,anchor:Rect,width:u32,height:u32,configure:u64,passive:bool,pointer_input:bool)->Result<(),Error> {
        if view==0 || self.popup_bounds(view).is_some() || width==0 || height==0 || width>self.width || height>self.height {return Err(Error::InvalidNode);}
        let bounds=self.place_popup(parent,anchor,width,height).ok_or(Error::InvalidNode)?;
        self.popups.try_reserve(1).map_err(|_|Error::NoSpace)?;
        // New root replaces the old grab; a child replaces only later children.
        let overlay_count=self.popups.iter().take_while(|p|p.passive).count();
        let keep=match parent {PopupParent::Desktop|PopupParent::Window(_)=>overlay_count,PopupParent::Surface(id)=>self.popups.iter().position(|p|p.view==id).ok_or(Error::InvalidNode)?+1};
        let node=self.scene.insert(None,Node::group())?;
        if !passive {
            if let Err(error)=self.scene.set_clip_radius(node, GROUP_RADIUS) {self.scene.remove(node)?;return Err(error);}
            if let Err(error)=self.scene.set_shadow(node, true) {self.scene.remove(node)?;return Err(error);}
        }
        if !passive && let Err(error)=self.dismiss_popup_from(keep) {self.scene.remove(node)?;return Err(error);}
        let popup=Popup{view,parent,anchor,bounds,node,requested_height:bounds.height,presented_configure:configure,configure,visible:false,ready:false,passive,pointer_input,blackout_output:None};
        if passive {self.popups.insert(overlay_count,popup);} else {self.popups.push(popup);}
        self.scene.raise(self.cursor)?;Ok(())
    }
    pub fn publish_popup(&mut self,view:u64,configure:u64,image:impl Into<super::Surface>)->Result<bool,Error> {
        self.publish_popup_damage(view, configure, image, None)
    }
    pub fn publish_popup_damage(&mut self,view:u64,configure:u64,image:impl Into<super::Surface>,damage_rects:Option<&[Rect]>)->Result<bool,Error> {
        let image=image.into();
        let Some(index)=self.popups.iter().position(|p|p.view==view && p.configure==configure && p.ready) else{return Ok(false);};
        let p=&self.popups[index];
        if (image.width(),image.height())!=(p.bounds.width,p.requested_height) {return Ok(false);}
        let bounds=self.place_popup(p.parent,p.anchor,image.width(),image.height()).ok_or(Error::InvalidNode)?;
        if (image.width(), image.height()) != (bounds.width, bounds.height) { return Ok(false); }
        let old=p.bounds;
        let was_visible=p.visible;
        let node=p.node;
        let damage_rect = |r: Rect| if p.passive { r } else { shadow_bounds(r) };
        let damage = if was_visible && bounds == old && let Some(rects) = damage_rects {
            self.prepare_damage(rects.iter().filter_map(|&r| {
                let c = super::clip_damage(bounds.width, bounds.height, r)?;
                Some(Rect { x: bounds.x + c.x, y: bounds.y + c.y, ..c })
            }))?
        } else {
            self.prepare_damage([damage_rect(old),damage_rect(bounds)].into_iter())?
        };
        self.scene.update(node,Node{position:Point{x:bounds.x,y:bounds.y},clip:None,content:image.content()})?;
        if !p.passive {
            self.scene.set_clip_radius(node, GROUP_RADIUS)?;
            self.scene.set_shadow(node, true)?;
        }
        self.popups[index].visible=true;
        self.popups[index].bounds=bounds;
        self.popups[index].presented_configure=configure;
        if let Some(damage)=damage {self.damage=damage;}
        if bounds!=old {self.sync_popups()?;} else {self.raise_popups()?;}
        Ok(true)
    }
    pub fn dismiss_popup(&mut self,view:u64)->Result<bool,Error> {
        let Some(index)=self.popups.iter().position(|p|p.view==view) else{return Ok(false);};
        if self.popups[index].passive {
            let (node,bounds,visible)={let p=&self.popups[index];(p.node,p.bounds,p.visible)};
            if visible {self.reserve_damage(bounds)?;}
            self.scene.remove(node)?;
            self.popups.remove(index);
            if visible {self.invalidate(bounds);}
        } else {self.dismiss_popup_from(index)?;}
        Ok(true)
    }
    pub fn dismiss_popups(&mut self)->Result<(),Error> {self.dismiss_popup_from(self.popups.iter().take_while(|p|p.passive).count())}
    fn dismiss_popup_from(&mut self,index:usize)->Result<(),Error> {
        let popup_damage = |p: &Popup| if p.passive { p.bounds } else { shadow_bounds(p.bounds) };
        let covered=self.popups[index..].iter().filter(|p|p.visible).all(|p|{
            let b = popup_damage(p);
            self.damage.iter().any(|r|
                r.x<=b.x && r.y<=b.y
                && i64::from(r.x)+i64::from(r.width)>=i64::from(b.x)+i64::from(b.width)
                && i64::from(r.y)+i64::from(r.height)>=i64::from(b.y)+i64::from(b.height))
        });
        let damage=if covered {None}else{self.prepare_damage(self.popups[index..].iter().filter(|p|p.visible).map(popup_damage))?};
        while self.popups.len()>index {let p=self.popups.pop().unwrap();self.scene.remove(p.node)?;}
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    pub(super) fn raise_popups(&mut self)->Result<(),Error> {
        for blackout in [false,true] {
            for popup in self.popups.iter().filter(|p|p.blackout_output.is_some()==blackout) {self.scene.raise(popup.node)?;}
        }
        self.scene.raise(self.cursor)?;Ok(())
    }
    pub(super) fn sync_popups(&mut self)->Result<(),Error> {
        let mut index=0;
        while index < self.popups.len() {
            let p=&self.popups[index];
            if p.blackout_output.is_some_and(|output|self.outputs.outputs().get(output)!=Some(&p.bounds)) {
                let view=p.view;self.dismiss_popup(view)?;continue;
            }
            if p.bounds.width>self.width || p.bounds.height>self.height {
                if p.passive {let view=p.view;self.dismiss_popup(view)?;continue;}
                return self.dismiss_popup_from(index);
            }
            let Some(bounds)=self.place_popup(p.parent,p.anchor,p.bounds.width,p.bounds.height) else {return self.dismiss_popup_from(index);};
            if (bounds.width, bounds.height) != (p.bounds.width, p.bounds.height) {
                if p.passive {let view=p.view;self.dismiss_popup(view)?;continue;}
                return self.dismiss_popup_from(index);
            }
            if bounds==p.bounds {index+=1;continue;}
            let (old,node,visible,passive)=(p.bounds,p.node,p.visible,p.passive);
            let mut value=self.scene.get(node)?.clone();value.position=Point{x:bounds.x,y:bounds.y};
            self.scene.update(node,value)?;self.popups[index].bounds=bounds;
            if visible {
                let expand = |r: Rect| if passive { r } else { shadow_bounds(r) };
                self.invalidate(expand(old));self.invalidate(expand(bounds));
            }
            index+=1;
        }
        self.raise_popups()
    }
}
