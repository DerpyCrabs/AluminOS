//! Copied app preference wire translation over the native typed service.
use aluminos_derp::preferences::*;
use aluminos_http::client::Request;
use aluminos_derp::local::Reply;
use crate::{web,web_json::{Error,Object,Output,Scalar}};
type Result<T>=core::result::Result<T,Error>;
fn boolean(object:&Object,name:&str)->Result<bool>{match object.get(name){Some(Scalar::Bool(value))=>Ok(*value),_=>Err(Error::Invalid)}}
fn truth(output:&mut Output,value:bool)->Result<()>{output.bytes(if value{b"true"}else{b"false"})}
fn columns(output:&mut Output,value:Columns)->Result<()>{output.bytes(b"{\"createdDate\":")?;truth(output,value.created_date)?;output.bytes(b",\"size\":")?;truth(output,value.size)?;output.bytes(b",\"favorite\":")?;truth(output,value.favorite)?;output.bytes(b",\"views\":")?;truth(output,value.views)?;output.bytes(b"}")}
fn auto_save(output:&mut Output,value:&Preferences)->Result<()>{
    output.bytes(b"{")?;for(index,(path,setting))in value.auto_save().iter().enumerate(){if index!=0{output.bytes(b",")?;}output.quote(path)?;output.bytes(b":{\"enabled\":")?;truth(output,setting.enabled)?;if let Some(read_only)=setting.read_only{output.bytes(b",\"readOnly\":")?;truth(output,read_only)?;}output.bytes(b"}")?;}output.bytes(b"}")
}
fn field(value:SortField)->&'static str{match value{SortField::Name=>"name",SortField::CreatedDate=>"createdDate",SortField::ModifiedDate=>"modifiedDate",SortField::Type=>"type",SortField::Size=>"size",SortField::Favorite=>"favorite",SortField::Views=>"views"}}
fn snapshot(value:&Preferences)->Result<Reply>{
    let mut body=Output::new();body.bytes(b"{\"viewModes\":{")?;for(index,(path,mode))in value.modes().iter().enumerate(){if index!=0{body.bytes(b",")?;}body.quote(path)?;body.bytes(b":")?;body.quote(match mode{ViewMode::List=>"list",ViewMode::Grid=>"grid"})?;}
    body.bytes(b"},\"sortOrders\":{")?;for(index,(path,sort))in value.sorts().iter().enumerate(){if index!=0{body.bytes(b",")?;}body.quote(path)?;body.bytes(b":{\"field\":")?;body.quote(field(sort.field))?;body.bytes(b",\"direction\":")?;body.quote(match sort.direction{Direction::Ascending=>"asc",Direction::Descending=>"desc"})?;body.bytes(b"}")?;}
    body.bytes(b"},\"fileColumns\":{\"media\":")?;columns(&mut body,value.columns(Scope::Media))?;body.bytes(b",\"workspace\":")?;columns(&mut body,value.columns(Scope::Workspace))?;
    body.bytes(b"},\"favorites\":[],\"sidebarFolders\":[],\"knowledgeBases\":[],\"customIcons\":{},\"autoSave\":")?;auto_save(&mut body,value)?;body.bytes(b",\"workspaceTaskbarPins\":[],\"workspaceTransition\":")?;body.quote(match value.transition(){Transition::Instant=>"instant",Transition::Fade=>"fade"})?;body.bytes(b"}")?;web::json(body)
}
pub(crate) fn dispatch(value:&mut Preferences,request:&Request)->Result<Reply>{match handle(value,request){Err(Error::Invalid)=>web::failure(400,"Invalid settings request"),result=>result}}
fn handle(value:&mut Preferences,request:&Request)->Result<Reply>{
    let path=request.path.split(|byte|*byte==b'?').next().unwrap_or(b"");
    if request.method==b"GET"&&path==b"/api/settings"{return snapshot(value);}
    if request.method!=b"POST"||!matches!(path,b"/api/settings/viewMode"|b"/api/settings/sortOrder"|b"/api/settings/autoSave"|b"/api/settings/fileColumns"|b"/api/settings/workspaceTransition"){return web::failure(501,"Setting operation is not yet available in the native service");}
    let object=Object::parse(&request.body)?;
    let operation=match path{
        b"/api/settings/viewMode"=>{let path=match object.get("path"){Some(Scalar::String(path))=>path.as_str(),_=>""};Operation::ViewMode(path,match object.string("viewMode")?{"list"=>ViewMode::List,"grid"=>ViewMode::Grid,_=>return Err(Error::Invalid)})},
        b"/api/settings/sortOrder"=>Operation::Sort(object.string("path")?,Sort{field:match object.string("field")?{"name"=>SortField::Name,"createdDate"=>SortField::CreatedDate,"modifiedDate"=>SortField::ModifiedDate,"type"=>SortField::Type,"size"=>SortField::Size,"favorite"=>SortField::Favorite,"views"=>SortField::Views,_=>return Err(Error::Invalid)},direction:match object.string("direction")?{"asc"=>Direction::Ascending,"desc"=>Direction::Descending,_=>return Err(Error::Invalid)}}),
        b"/api/settings/autoSave"=>Operation::AutoSave(object.string("filePath")?,AutoSave{enabled:boolean(&object,"enabled")?,read_only:match object.get("readOnly"){None=>None,Some(Scalar::Bool(value))=>Some(*value),_=>return Err(Error::Invalid)}}),
        b"/api/settings/fileColumns"=>Operation::Columns(match object.string("scope")?{"media"=>Scope::Media,"workspace"=>Scope::Workspace,_=>return Err(Error::Invalid)},Columns{created_date:boolean(&object,"createdDate")?,size:boolean(&object,"size")?,favorite:boolean(&object,"favorite")?,views:boolean(&object,"views")?}),
        b"/api/settings/workspaceTransition"=>Operation::Transition(match object.string("value")?{"instant"=>Transition::Instant,"fade"=>Transition::Fade,_=>return Err(Error::Invalid)}),
        _=>return Err(Error::Invalid),
    };
    let update=match value.prepare(operation){Ok(update)=>update,Err(aluminos_derp::Error::Capacity)=>return Err(Error::Capacity),Err(aluminos_derp::Error::Path)=>return Err(Error::Invalid),Err(_)=>return web::failure(500,"Native settings admission failed")};
    let mut body=Output::new();body.bytes(b"{\"success\":true")?;if path==b"/api/settings/autoSave"{body.bytes(b",\"autoSave\":")?;auto_save(&mut body,update.value())?;}if path==b"/api/settings/workspaceTransition"{body.bytes(b",\"workspaceTransition\":")?;body.quote(match update.value().transition(){Transition::Instant=>"instant",Transition::Fade=>"fade"})?;}body.bytes(b"}")?;
    // Response allocation must succeed before the prepared native mutation.
    let response=web::json(body)?;if value.commit(update).is_err(){return web::failure(409,"Native settings changed before commit");}Ok(response)
}
