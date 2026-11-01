//! First native port of the copied server's library/editor/media operations.
//! Direct typed calls over native storage, in the same image/privilege domain.
//! This core is not yet a frontend resource route or complete backend parity.
use alloc::{string::String,vec::Vec};
use aluminos_filesystem::{Filesystem,AtomicReplace,NodeKind};
use sha2::{Digest,Sha256};
use crate::{Kind,Target,owned_string};
pub const MAX_TEXT_BYTES:usize=16*1024*1024;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum BackendError {Path,Capacity,Missing,Directory,NotDirectory,ReadOnly,Conflict,Binary,Encoding,TooLarge,Exhausted,Storage(aluminos_filesystem::Error)}
type Result<T>=core::result::Result<T,BackendError>;
fn storage(error:aluminos_filesystem::Error)->BackendError{use aluminos_filesystem::Error as E;match error{E::AlreadyExists=>BackendError::Conflict,E::NotFound=>BackendError::Missing,E::IsDirectory=>BackendError::Directory,E::NotDirectory=>BackendError::NotDirectory,E::InvalidPath=>BackendError::Path,E::NoSpace=>BackendError::Capacity,E::FileTooLarge=>BackendError::TooLarge,E::ReadOnly=>BackendError::ReadOnly,_=>BackendError::Storage(error)}}
#[derive(Debug,PartialEq,Eq)]
pub struct Entry {pub path:String,pub name:String,pub kind:Kind,pub size:u64}
#[derive(Debug,PartialEq,Eq)]
pub struct Text {pub content:String,pub hash:[u8;32]}
pub struct Library<F:Filesystem>{files:F,root:String,editable:bool,revision:u64}
impl<F:Filesystem> Library<F>{
    pub fn new(mut files:F,root:&str,editable:bool)->Result<Self>{
        if root!="/"&&(!root.starts_with('/')||!valid_relative(&root[1..],false)){return Err(BackendError::Path);}
        if files.metadata(root).map_err(storage)?.kind!=NodeKind::Directory{return Err(BackendError::NotDirectory);}
        Ok(Self{files,root:owned_string(root).map_err(|_|BackendError::Capacity)?,editable,revision:1})
    }
    pub fn revision(&self)->u64{self.revision}
    pub fn editable(&self)->bool{self.editable}
    pub fn entry(&mut self,path:&str)->Result<Entry>{
        let absolute=self.absolute(path,false)?;let metadata=self.files.metadata(&absolute).map_err(storage)?;
        Ok(Entry{path:owned_string(path).map_err(|_|BackendError::Capacity)?,name:owned_string(path.rsplit('/').next().ok_or(BackendError::Path)?).map_err(|_|BackendError::Capacity)?,kind:if metadata.kind==NodeKind::Directory{Kind::Directory}else{media_kind(path)},size:metadata.len})
    }
    fn absolute(&self,path:&str,root:bool)->Result<String>{
        if !valid_relative(path,root){return Err(BackendError::Path);}
        let mut result=owned_string(&self.root).map_err(|_|BackendError::Capacity)?;
        if !path.is_empty(){result.try_reserve(path.len().checked_add(1).ok_or(BackendError::TooLarge)?).map_err(|_|BackendError::Capacity)?;if result!="/"{result.push('/');}result.push_str(path);}
        Ok(result)
    }
    pub fn resolve(&mut self,path:&str,reader:bool)->Result<Target>{
        let absolute=self.absolute(path,true)?;let metadata=self.files.metadata(&absolute).map_err(storage)?;
        let kind=if metadata.kind==NodeKind::Directory{Kind::Directory}else{media_kind(path)};
        Target::new(path,kind,reader).map_err(|error|match error{crate::Error::Capacity=>BackendError::Capacity,_=>BackendError::Path})
    }
    pub fn list(&mut self,directory:&str)->Result<Vec<Entry>>{
        let absolute=self.absolute(directory,true)?;let entries=self.files.read_dir(&absolute).map_err(storage)?;
        let mut result=Vec::new();result.try_reserve(entries.len()).map_err(|_|BackendError::Capacity)?;
        for entry in entries{
            if !valid_relative(&entry.name,false)||entry.name.contains('/'){return Err(BackendError::Path);}
            let mut path=owned_string(directory).map_err(|_|BackendError::Capacity)?;path.try_reserve(entry.name.len().checked_add(1).ok_or(BackendError::TooLarge)?).map_err(|_|BackendError::Capacity)?;
            if !directory.is_empty(){path.push('/');}path.push_str(&entry.name);
            let kind=if entry.metadata.kind==NodeKind::Directory{Kind::Directory}else{media_kind(&entry.name)};
            result.push(Entry{path,name:entry.name,kind,size:entry.metadata.len});
        }Ok(result)
    }
    /// Logical file bytes in an entry tree. Metadata traversal copies no
    /// payloads, and all traversal/name storage is fallible before mutation.
    pub fn tree_bytes(&mut self,path:&str)->Result<u64>{
        let entry=self.entry(path)?;if entry.kind!=Kind::Directory{return Ok(entry.size);}
        let mut directories=Vec::new();directories.try_reserve(1).map_err(|_|BackendError::Capacity)?;directories.push(entry.path);
        let mut total=0u64;
        while let Some(directory)=directories.pop(){for child in self.list(&directory)?{if child.kind==Kind::Directory{directories.try_reserve(1).map_err(|_|BackendError::Capacity)?;directories.push(child.path);}else{total=total.checked_add(child.size).ok_or(BackendError::TooLarge)?;}}}
        Ok(total)
    }
    pub fn read_media(&mut self,path:&str,offset:u64,output:&mut[u8])->Result<usize>{let absolute=self.absolute(path,false)?;self.files.read(&absolute,offset,output).map_err(storage)}
    pub fn read_text(&mut self,path:&str)->Result<Text>{
        let absolute=self.absolute(path,false)?;let size=self.text_size(&absolute)?;
        let mut bytes=Vec::new();bytes.try_reserve_exact(size).map_err(|_|BackendError::Capacity)?;bytes.resize(size,0);
        let mut offset=0;while offset<size{let count=self.files.read(&absolute,offset as u64,&mut bytes[offset..]).map_err(storage)?;if count==0||count>size-offset{return Err(BackendError::Storage(aluminos_filesystem::Error::Io));}offset+=count;}
        if bytes.contains(&0){return Err(BackendError::Binary);}
        let hash=Sha256::digest(&bytes).into();let content=String::from_utf8(bytes).map_err(|_|BackendError::Encoding)?;
        Ok(Text{content,hash})
    }
    fn text_size(&mut self,absolute:&str)->Result<usize>{
        let metadata=self.files.metadata(absolute).map_err(storage)?;if metadata.kind!=NodeKind::File{return Err(BackendError::Directory);}
        let size=usize::try_from(metadata.len).map_err(|_|BackendError::TooLarge)?;if size>MAX_TEXT_BYTES{return Err(BackendError::TooLarge);}Ok(size)
    }
    fn hash(&mut self,absolute:&str)->Result<[u8;32]>{
        let size=self.text_size(absolute)?;let mut offset=0;let mut buffer=[0;4096];let mut hash=Sha256::new();
        while offset<size{let count=self.files.read(absolute,offset as u64,&mut buffer[..(size-offset).min(4096)]).map_err(storage)?;if count==0||count>(size-offset).min(4096){return Err(BackendError::Storage(aluminos_filesystem::Error::Io));}hash.update(&buffer[..count]);offset+=count;}
        Ok(hash.finalize().into())
    }
}
impl<F:AtomicReplace> Library<F>{
    pub fn save_text(&mut self,path:&str,content:&str,expected:Option<[u8;32]>)->Result<[u8;32]>{
        if !self.editable{return Err(BackendError::ReadOnly);}
        if content.len()>MAX_TEXT_BYTES{return Err(BackendError::TooLarge);}
        let absolute=self.absolute(path,false)?;let current=self.hash(&absolute)?;
        if expected.is_some_and(|expected|expected!=current){return Err(BackendError::Conflict);}
        let next=self.revision.checked_add(1).ok_or(BackendError::Exhausted)?;
        let mut bytes=Vec::new();bytes.try_reserve_exact(content.len()).map_err(|_|BackendError::Capacity)?;bytes.extend_from_slice(content.as_bytes());
        let hash=Sha256::digest(&bytes).into();
        self.files.replace_file(&absolute,bytes).map_err(|failure|storage(failure.error))?;
        self.revision=next;Ok(hash)
    }
}
impl<F:aluminos_filesystem::ReadSnapshot> Library<F>{
    pub fn reader(&mut self,path:&str)->Result<F::Reader>{let absolute=self.absolute(path,false)?;self.files.read_snapshot(&absolute).map_err(storage)}
}
impl<F:aluminos_filesystem::AtomicTransfer> Library<F>{
    /// Transfer one complete entry tree inside this Library. Caller-owned
    /// replies/events must be prepared before invoking this exclusive mutation.
    /// Immutable readers retain the versions opened before a move/replacement.
    pub fn transfer_entry(&mut self,source:&str,destination:&str,mode:aluminos_filesystem::TransferMode,replace:bool)->Result<()>{
        if !self.editable{return Err(BackendError::ReadOnly);}
        let source=self.absolute(source,false)?;
        let destination=self.absolute(destination,false)?;
        let next=self.revision.checked_add(1).ok_or(BackendError::Exhausted)?;
        self.files.transfer(&source,&destination,mode,replace).map_err(storage)?;
        self.revision=next;
        Ok(())
    }
}
pub(crate) fn valid_relative(path:&str,root:bool)->bool{
    (root&&path.is_empty())||(!path.is_empty()&&!path.starts_with('/')&&!path.chars().any(|c|c.is_control()||c=='\\')&&!path.split('/').any(|part|part.is_empty()||part=="."||part==".."))
}
pub(crate) fn media_kind(path:&str)->Kind{
    let name=path.rsplit('/').next().unwrap_or(path);
    if ["makefile","dockerfile","readme","license",".bashrc",".zshrc",".profile",".bash_profile",".bash_logout",".gitignore",".gitattributes",".editorconfig",".env",".npmrc"].iter().any(|special|name.eq_ignore_ascii_case(special))||name.get(..5).is_some_and(|prefix|prefix.eq_ignore_ascii_case(".env.")){return Kind::Text;}
    let kind=crate::associations::classify(path,false).unwrap_or(Kind::Other);
    if kind!=Kind::Reader{return kind;}
    if path.get(path.len().saturating_sub(4)..).is_some_and(|suffix|suffix.eq_ignore_ascii_case(".pdf")){Kind::Pdf}
    else if [".docx",".odt"].iter().any(|suffix|path.get(path.len().saturating_sub(suffix.len())..).is_some_and(|actual|actual.eq_ignore_ascii_case(suffix))){Kind::Document}else{Kind::Reader}
}

impl<F:aluminos_filesystem::AtomicCreate> Library<F>{
    /// Create a complete text document atomically, without publishing an empty
    /// file before payload allocation. Parent must already exist.
    pub fn create_text(&mut self,path:&str,content:&str)->Result<()>{
        if !self.editable{return Err(BackendError::ReadOnly);}if content.len()>MAX_TEXT_BYTES{return Err(BackendError::TooLarge);}let absolute=self.absolute(path,false)?;let next=self.revision.checked_add(1).ok_or(BackendError::Exhausted)?;let mut bytes=Vec::new();bytes.try_reserve_exact(content.len()).map_err(|_|BackendError::Capacity)?;bytes.extend_from_slice(content.as_bytes());self.files.create_file_with(&absolute,bytes).map_err(|failure|storage(failure.error))?;self.revision=next;Ok(())
    }
}
impl<F:Filesystem> Library<F>{
    pub fn create_directory(&mut self,path:&str)->Result<()>{
        if !self.editable{return Err(BackendError::ReadOnly);}let absolute=self.absolute(path,false)?;let next=self.revision.checked_add(1).ok_or(BackendError::Exhausted)?;self.files.create_dir(&absolute).map_err(storage)?;self.revision=next;Ok(())
    }
    /// No recursive deletion is provided by the native service. Inspect before
    /// preparing a reply; the exclusive mutation rechecks before committing.
    pub fn removal_kind(&mut self,path:&str)->Result<NodeKind>{
        if !self.editable{return Err(BackendError::ReadOnly);}let absolute=self.absolute(path,false)?;let kind=self.files.metadata(&absolute).map_err(storage)?.kind;if kind==NodeKind::Directory&&!self.files.read_dir(&absolute).map_err(storage)?.is_empty(){return Err(BackendError::Storage(aluminos_filesystem::Error::DirectoryNotEmpty));}Ok(kind)
    }
    pub fn remove_entry(&mut self,path:&str)->Result<()>{
        self.removal_kind(path)?;let absolute=self.absolute(path,false)?;let next=self.revision.checked_add(1).ok_or(BackendError::Exhausted)?;self.files.remove(&absolute).map_err(storage)?;self.revision=next;Ok(())
    }
}
