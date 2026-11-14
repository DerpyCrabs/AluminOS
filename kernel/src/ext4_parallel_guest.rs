//! Disposable native transport qualification for independent read lanes.
#![forbid(unsafe_code)]
use aluminos_block::BlockDevice;
use aluminos_ext4::{WriteSession,SessionEvent,CreateOptions,owner::{Owner,Request}};
fn event<D:BlockDevice>(s:&mut WriteSession<D>)->Result<SessionEvent,&'static str>{
    for _ in 0..2_000_000{if let Some(e)=s.poll().map_err(|_|"parallel fixture poll")?{return Ok(e)}}Err("parallel fixture timeout")
}
pub fn qualify<D:BlockDevice>(mut session:WriteSession<D>)->Result<WriteSession<D>,&'static str>{
    session.open_directory("/").map_err(|_|"parallel root")?;
    let SessionEvent::Opened(root,_)=event(&mut session)?else{return Err("parallel root event")};
    session.create(root,"parallel-read",CreateOptions{mode:0x81a4,uid:1000,gid:1000,generation:20,seconds:123456789,nanoseconds:0}).map_err(|_|"parallel create")?;
    if !matches!(event(&mut session)?,SessionEvent::Created{..}){return Err("parallel create event")}
    let mut files=alloc::vec::Vec::new();
    for _ in 0..4{
        session.open_path("/parallel-read").map_err(|_|"parallel open")?;
        let SessionEvent::Opened(file,_)=event(&mut session)?else{return Err("parallel open event")};files.push(file);
    }
    let data:alloc::vec::Vec<u8>=(0..16384).map(|i|(i%251) as u8).collect();
    session.append(files[0],&data,123456789,0).map_err(|_|"parallel append")?;
    if !matches!(event(&mut session)?,SessionEvent::Written{bytes:16384,..}){return Err("parallel append event")}
    let mut owner=Owner::new(session).map_err(|_|"parallel owner")?;
    let mut tickets=alloc::vec::Vec::new();
    for index in 0..4{tickets.push(owner.submit(Request::Read{file:files[0],offset:index as u64*4096,length:4096}).map_err(|_|"parallel submit")?);}
    // The barrier must wait for all readers before close can retire the inode.
    let close=owner.submit(Request::Close(files[0])).map_err(|_|"parallel close")?;
    let mut seen=[false;4];let mut closed=false;
    for _ in 0..2_000_000{
        owner.poll();while let Some((ticket,result))=owner.take(){
            if ticket==close{
                if !seen.iter().all(|&v|v)||!matches!(result,Ok(SessionEvent::Closed(f)) if f==files[0]){return Err("parallel close ordering")}
                closed=true;
            }else{
                let index=tickets.iter().position(|&t|t==ticket).ok_or("parallel ticket")?;
                let SessionEvent::Read(bytes)=result.map_err(|_|"parallel read")?else{return Err("parallel read event")};
                if seen[index]||bytes!=data[index*4096..(index+1)*4096]{return Err("parallel read content")}
                seen[index]=true;
            }
        }
        if closed{break}
    }
    if !closed||owner.read_stats().peak_active!=4{return Err("parallel progress")}
    let mut session=owner.into_session().map_err(|_|"parallel drain")?;
    for &file in &files[1..]{session.close(file).map_err(|_|"parallel alias close")?;}
    session.unlink(root,"parallel-read",123456789,0).map_err(|_|"parallel unlink")?;
    if !matches!(event(&mut session)?,SessionEvent::Unlinked{..}){return Err("parallel unlink event")}
    session.close(root).map_err(|_|"parallel root close")?;Ok(session)
}
