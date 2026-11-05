//! A bounded, fair observation of independently completing display outputs.
#![forbid(unsafe_code)]
pub fn ready<T,E>(count:usize,cursor:&mut usize,mut poll:impl FnMut(usize)->Result<Option<T>,E>)->Result<Option<(usize,T)>,E> {
    if count==0 {return Ok(None);}
    let mut index=*cursor%count;
    for _ in 0..count {
        *cursor=(index+1)%count;
        if let Some(value)=poll(index)? {return Ok(Some((index,value)));}
        index=*cursor;
    }
    Ok(None)
}
