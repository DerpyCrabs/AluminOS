//! Supported native HTTPS DNS authority validation, independent of a browser.
use alloc::string::String;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error { Invalid, Unsupported, Capacity }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct HttpsOrigin {host:String,port:u16}
impl HttpsOrigin {
    pub fn parse(value:&str)->Result<Self,Error>{
        let (scheme,rest)=value.split_once("://").ok_or(Error::Invalid)?;
        if !scheme.eq_ignore_ascii_case("https"){return Err(Error::Unsupported);}
        Self::parse_authority(rest.strip_suffix('/').unwrap_or(rest))
    }
    /// Validate the authority already separated by a URL consumer.
    pub fn parse_authority(authority:&str)->Result<Self,Error>{
        if authority.is_empty()||authority.bytes().any(|b|!(33..=126).contains(&b)||matches!(b,b'/'|b'?'|b'#'|b'\\'|b'@')){return Err(Error::Invalid);}
        let mut parts=authority.split(':');let host=parts.next().ok_or(Error::Invalid)?;let port=parts.next();
        if parts.next().is_some()||host.is_empty()||host.len()>253{return Err(Error::Invalid);}
        let numeric=|label:&str|label.bytes().all(|b|b.is_ascii_digit())||label.strip_prefix("0x").or_else(||label.strip_prefix("0X")).is_some_and(|s|!s.is_empty()&&s.bytes().all(|b|b.is_ascii_hexdigit()));
        if host.split('.').all(numeric)||host.split('.').any(|s|s.is_empty()||s.len()>63||!s.as_bytes()[0].is_ascii_alphanumeric()||!s.as_bytes()[s.len()-1].is_ascii_alphanumeric()||!s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-')){return Err(Error::Invalid);}
        let port=match port{None=>443,Some(text)=>{
            if text.is_empty(){return Err(Error::Invalid);}
            let port=text.bytes().try_fold(0u16,|n,b|if b.is_ascii_digit(){n.checked_mul(10)?.checked_add(u16::from(b-b'0'))}else{None}).ok_or(Error::Invalid)?;
            if port==0{return Err(Error::Invalid);}port
        }};
        let mut name=String::new();name.try_reserve(host.len()).map_err(|_|Error::Capacity)?;name.push_str(host);name.make_ascii_lowercase();
        Ok(Self{host:name,port})
    }
    pub fn into_parts(self)->(String,u16){(self.host,self.port)}
    pub fn host(&self)->&str{&self.host}
    pub fn port(&self)->u16{self.port}
    pub fn canonical(&self)->Result<String,Error>{
        use core::fmt::Write;
        let mut value=String::new();value.try_reserve(8+self.host.len()+6).map_err(|_|Error::Capacity)?;
        value.push_str("https://");value.push_str(&self.host);
        if self.port!=443{write!(value,":{}",self.port).map_err(|_|Error::Capacity)?;}
        Ok(value)
    }
}
