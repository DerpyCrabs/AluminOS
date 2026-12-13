//! Region handles and DC clipping. Selected and saved clips own their geometry.
use super::{RECT, copy, get, kernel, put, win64_fn, with_gdi};
use alloc::vec::Vec;
use aluminos_win64::gdi::{Region,HdcEntry};

fn create(rect:RECT)->u64 {
    Region::rect(rect).map_or(0,|r|with_gdi(|g|g.create_region(r)))
}

fn write_box(region:&Region,out:u64)->i32 {
    if put(out,region.bounds().unwrap_or_default()){region.complexity()}else{0}
}

fn intersect(hdc:u64,r:RECT,mode:i32)->i32{
    with_gdi(|g|{
        let dc=g.dcs.get(&hdc)?;
        let region=if r.left>=r.right||r.top>=r.bottom{Region::default()}else{
            Region::rect(r.offset(dc.origin.0,dc.origin.1)?)?
        };
        g.clip(hdc,Some(region),mode)
    }).unwrap_or(0)
}

macro_rules! region_api {
    ($(fn $name:ident ($($arg:ident:$ty:ty),*) -> $ret:ty $body:block)*) => {
        win64_fn! {
            $(pub(crate) fn $name($($arg:$ty),*) -> $ret { kernel(|_| $body) })*
        }
    };
}

region_api! {
fn CreateRectRgn(left:i32,top:i32,right:i32,bottom:i32)->u64{
    create(RECT{left,top,right,bottom})
}
fn CreateRectRgnIndirect(ptr:u64)->u64{get::<RECT>(ptr).map_or(0,create)}
fn SetRectRgn(h:u64,left:i32,top:i32,right:i32,bottom:i32)->i32{
    let Some(r)=Region::rect(RECT{left,top,right,bottom}) else{return 0};
    with_gdi(|g|g.regions.get_mut(&h).map_or(0,|old|{*old=r;1}))
}
fn GetRgnBox(h:u64,out:u64)->i32{
    with_gdi(|g|g.regions.get(&h).map_or(0,|r|write_box(r,out)))
}
fn EqualRgn(a:u64,b:u64)->i32{
    with_gdi(|g|i32::from(g.regions.get(&a).is_some_and(|r|Some(r)==g.regions.get(&b))))
}
fn OffsetRgn(h:u64,x:i32,y:i32)->i32{
    with_gdi(|g|g.regions.get_mut(&h)?.offset(x,y)).unwrap_or(0)
}
fn CombineRgn(dst:u64,a:u64,b:u64,mode:i32)->i32{
    with_gdi(|g|g.combine_region(dst,a,b,mode).unwrap_or(0))
}
fn PtInRegion(h:u64,x:i32,y:i32)->i32{
    with_gdi(|g|i32::from(g.regions.get(&h).is_some_and(|r|r.contains(x,y))))
}
fn RectInRegion(h:u64,ptr:u64)->i32{
    let Some(rect)=get::<RECT>(ptr) else{return 0};
    with_gdi(|g|i32::from(g.regions.get(&h).is_some_and(|r|r.rectangles().iter().any(|p|p.intersect(rect).is_some()))))
}
fn GetRegionData(h:u64,cap:u32,out:u64)->u32{
    with_gdi(|g|{
        let Some(r)=g.regions.get(&h) else{return 0};
        let count=r.rectangles().len() as u32;
        let size=32+count*16;
        if out==0{return size}
        if cap<size || out.checked_add(u64::from(size)).is_none(){return 0}
        if !put(out,[32u32,1,count,size-32]) || !put(out+16,r.bounds().unwrap_or_default())
            || !copy(out+32,r.rectangles()){return 0}
        size
    })
}
fn ExtCreateRegion(transform:u64,size:u32,ptr:u64)->u64{
    if transform!=0 || size<32 || ptr.checked_add(u64::from(size)).is_none(){return 0}
    let Some([32,1,count,_])=get::<[u32;4]>(ptr) else{return 0};
    if count>65536 || count>(size-32)/16{return 0}
    let mut rects=Vec::with_capacity(count as usize);
    for i in 0..count {
        let Some(r)=get::<RECT>(ptr+32+16*u64::from(i)) else{return 0};
        rects.push(r);
    }
    Region::from_rects(&rects).map_or(0,|r|with_gdi(|g|g.create_region(r)))
}
fn SelectClipRgn(hdc:u64,h:u64)->i32{with_gdi(|g|g.select_clip_region(hdc,h,5).unwrap_or(0))}
fn ExtSelectClipRgn(hdc:u64,h:u64,mode:i32)->i32{with_gdi(|g|g.select_clip_region(hdc,h,mode).unwrap_or(0))}
fn IntersectClipRect(hdc:u64,left:i32,top:i32,right:i32,bottom:i32)->i32{
    intersect(hdc,RECT{left,top,right,bottom},1)
}
fn ExcludeClipRect(hdc:u64,left:i32,top:i32,right:i32,bottom:i32)->i32{
    intersect(hdc,RECT{left,top,right,bottom},4)
}
fn GetClipBox(hdc:u64,out:u64)->i32{
    with_gdi(|g|{
        let dc=g.dcs.get(&hdc)?;
        let mut r=g.visible_region(hdc)?;
        r.offset(dc.origin.0.checked_neg()?,dc.origin.1.checked_neg()?)?;
        Some(write_box(&r,out))
    }).unwrap_or(0)
}
fn GetClipRgn(hdc:u64,h:u64)->i32{
    with_gdi(|g|{
        let Some(dc)=g.dcs.get(&hdc) else{return -1};
        let Some(dst)=g.regions.get_mut(&h) else{return -1};
        let Some(clip)=&dc.clip else{return 0};
        *dst=clip.clone();
        1
    })
}
fn SaveDC(hdc:u64)->i32{with_gdi(|g|g.dcs.get_mut(&hdc).map_or(0,HdcEntry::save))}
fn RestoreDC(hdc:u64,level:i32)->i32{
    with_gdi(|g|i32::from(g.dcs.get_mut(&hdc).is_some_and(|dc|dc.restore(level))))
}
fn GetViewportOrgEx(hdc:u64,out:u64)->i32{
    with_gdi(|g|i32::from(g.dcs.get(&hdc).is_some_and(|dc|put(out,[dc.origin.0,dc.origin.1]))))
}
fn SetViewportOrgEx(hdc:u64,x:i32,y:i32,out:u64)->i32{
    with_gdi(|g|{
        let Some(dc)=g.dcs.get_mut(&hdc) else{return 0};
        if out!=0{put(out,[dc.origin.0,dc.origin.1]);}
        dc.origin=(x,y);
        1
    })
}
fn SetDCBrushColor(hdc:u64,color:u32)->u32{
    with_gdi(|g|g.dcs.get_mut(&hdc).map_or(u32::MAX,|dc|core::mem::replace(&mut dc.dc_brush_color,color)))
}
fn SetDCPenColor(hdc:u64,color:u32)->u32{
    with_gdi(|g|g.dcs.get_mut(&hdc).map_or(u32::MAX,|dc|core::mem::replace(&mut dc.dc_pen_color,color)))
}
}
