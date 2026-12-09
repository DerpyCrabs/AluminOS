//! Bounded runtime session request, independent of the kernel build.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Application { Browser, VkQuake, IntelOffscreen }
impl Application {
    pub fn parse(bytes:&[u8])->Option<Self> {
        match bytes {b"browser\n"=>Some(Self::Browser),b"vkquake\n"=>Some(Self::VkQuake),b"intel-offscreen\n"=>Some(Self::IntelOffscreen),_=>None}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_request_is_exact_and_never_falls_back() {
        assert_eq!(Application::parse(b"browser\n"),Some(Application::Browser));
        assert_eq!(Application::parse(b"vkquake\n"),Some(Application::VkQuake));
        assert_eq!(Application::parse(b"intel-offscreen\n"),Some(Application::IntelOffscreen));
        for bad in [b"".as_slice(),b"vkquake",b"browser\nvkquake\n",b"vkquake\0\n",b"other\n"] {
            assert_eq!(Application::parse(bad),None);
        }
    }
}

/// Owned early-boot URL, captured before the heap and module teardown.
pub struct BrowserUrl { bytes:[u8;2048], len:usize }
impl BrowserUrl {
    pub fn parse(bytes:&[u8])->Option<Self> {
        if bytes.is_empty() || bytes.len()>2048 {return None;}
        let text=core::str::from_utf8(bytes).ok()?;
        if text.chars().any(|c|c.is_control() || c.is_whitespace()) || text.contains('\\') {return None;}
        if matches!(text, "about:blank" | "about:newtab" | "about:desktop") {
            let mut owned=[0;2048];owned[..bytes.len()].copy_from_slice(bytes);
            return Some(Self{bytes:owned,len:bytes.len()});
        }
        let rest=text.strip_prefix("https://").or_else(||text.strip_prefix("http://"))?;
        let authority=rest.split(['/', '?', '#']).next()?;
        if authority.is_empty() || authority.contains('@') {return None;}
        // Keep launch authority unambiguous. IPv6 literals use brackets;
        // an optional explicit port must fit the transport's u16 port type.
        let (host,port)=if authority.starts_with('[') {
            let end=authority.find(']')?;
            let host=&authority[1..end];
            if !host.contains(':') || !host.bytes().all(|b|b.is_ascii_hexdigit() || b==b':' || b==b'.') {return None;}
            let tail=&authority[end+1..];
            (host,if tail.is_empty(){None}else{Some(tail.strip_prefix(':')?)})
        }else{
            let mut parts=authority.split(':');
            let host=parts.next()?;let port=parts.next();
            if parts.next().is_some() || !host.chars().all(|c|c.is_alphanumeric() || c=='.' || c=='-') {return None;}
            (host,port)
        };
        if host.is_empty(){return None;}
        if let Some(port)=port {if port.is_empty() || !port.bytes().all(|b|b.is_ascii_digit()) || port.parse::<u16>().is_err(){return None;}}
        let mut owned=[0;2048];owned[..bytes.len()].copy_from_slice(bytes);
        Some(Self{bytes:owned,len:bytes.len()})
    }
    pub fn from_browser_argument(argv: &[u8]) -> Option<Self> {
        let url = Self::parse(argv.strip_suffix(&[0])?)?;
        url.as_str().starts_with("https://").then_some(url)
    }
    pub fn as_str(&self)->&str {core::str::from_utf8(&self.bytes[..self.len]).expect("validated URL")}
}
#[cfg(test)]
mod browser_url_tests {
    use super::*;
    #[test]
    fn browser_launch_accepts_one_terminated_https_url() {
        assert!(BrowserUrl::from_browser_argument(b"https://example.org:8443/path?q=1\0").is_some());
        for invalid in [b"https://example.org".as_slice(), b"http://example.org\0",
                        b"https://a\0https://b\0", b"\0", b"https://user@a\0"] {
            assert!(BrowserUrl::from_browser_argument(invalid).is_none());
        }
    }
    #[test]
    fn runtime_url_is_bounded_owned_http_input() {
        for good in ["https://www.google.com/","https://aluminos.test/browser","http://127.0.0.1:8080/path?q=1#x","about:blank","about:newtab","about:desktop"] {
            let bytes=good.as_bytes().to_vec();let value=BrowserUrl::parse(&bytes).unwrap();drop(bytes);assert_eq!(value.as_str(),good);
        }
        for bad in [b"".as_slice(),b"https://",b"https:///path",b"https://a/\n",b"https://a/\0",b"https://a/\r",b"https://a/ b",b"https://a/\xff",b"file:///a",b"https://a:bad/",b"https://a:65536/",b"https://a/\nhttps://b/"] {
            assert!(BrowserUrl::parse(bad).is_none());
        }
        assert!(BrowserUrl::parse(&[b'a';2049]).is_none());
    }
}
