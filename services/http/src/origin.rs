use crate::http_ffi as ffi;
use alloc::string::String;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    Capacity,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpsOrigin {
    host: String,
    service: u16,
    canonical: String,
}
impl HttpsOrigin {
    pub fn parse(value: &str) -> Result<Self, Error> {
        Self::read(value, false)
    }
    pub fn parse_authority(authority: &str) -> Result<Self, Error> {
        Self::read(authority, true)
    }
    fn read(value: &str, bare: bool) -> Result<Self, Error> {
        let (r, bytes) = ffi::bytes(|dst| ffi::http_origin(value.as_bytes(), bare, dst))
            .map_err(|_| Error::Capacity)?;
        match r.error {
            0 => (),
            2 => return Err(Error::Unsupported),
            3 => return Err(Error::Capacity),
            _ => return Err(Error::Invalid),
        }
        let canonical = String::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        let start = "https://".len();
        let mut host = String::new();
        host.try_reserve_exact(r.detail)
            .map_err(|_| Error::Capacity)?;
        host.push_str(&canonical[start..start + r.detail]);
        Ok(Self {
            host,
            service: r.kind as u16,
            canonical,
        })
    }
    pub fn into_parts(self) -> (String, u16) {
        (self.host, self.service)
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn port(&self) -> u16 {
        self.service
    }
    pub fn canonical(&self) -> Result<String, Error> {
        let mut value = String::new();
        value
            .try_reserve_exact(self.canonical.len())
            .map_err(|_| Error::Capacity)?;
        value.push_str(&self.canonical);
        Ok(value)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Redirect {
    pub url: String,
    pub path_offset: usize,
    pub rewrite_to_get: bool,
    pub filter_credentials: bool,
    pub secure: bool,
}

/// Resolve a Location against the current URL. The caller authorizes the new destination.
pub fn redirect(
    base: &str,
    method: &[u8],
    status: u16,
    location: &str,
    hops: usize,
    allow_downgrade: bool,
) -> Result<Option<Redirect>, crate::Error> {
    let (r, bytes) = ffi::bytes(|dst| {
        ffi::http_redirect(
            base.as_bytes(),
            method,
            status,
            location.as_bytes(),
            hops,
            if allow_downgrade { 2 } else { 1 },
            dst,
        )
    })?;
    r.checked()?;
    if r.kind & 1 == 0 {
        return Ok(None);
    }
    Ok(Some(Redirect {
        url: String::from_utf8(bytes).map_err(|_| crate::Error::Invalid)?,
        path_offset: r.detail,
        rewrite_to_get: r.kind & 2 != 0,
        filter_credentials: r.kind & 4 != 0,
        secure: r.kind & 8 != 0,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_name_and_authority_agree() {
        let origin = HttpsOrigin::parse("HTTPS://ExAmple.test:443/").unwrap();
        assert_eq!(
            origin,
            HttpsOrigin::parse_authority("example.test").unwrap()
        );
        assert_eq!(origin.canonical().unwrap(), "https://example.test");
        let other = HttpsOrigin::parse_authority("EXAMPLE.test:8443").unwrap();
        assert_eq!(other.canonical().unwrap(), "https://example.test:8443");
        assert_eq!(other.into_parts(), (String::from("example.test"), 8443));
        assert_eq!(
            HttpsOrigin::parse_authority("user@example.test"),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn redirect_preserves_policy_and_path_boundary() {
        let base = "https://app.test/a/b";
        let target = redirect(base, b"POST", 302, "//data.test:443/c/../d#x", 0, false)
            .unwrap()
            .unwrap();
        assert_eq!(target.url, "https://data.test/d");
        assert_eq!(&target.url[target.path_offset..], "/d");
        assert!(target.secure && target.filter_credentials && target.rewrite_to_get);
        assert_eq!(
            redirect(base, b"GET", 307, "http://app.test/", 0, false),
            Err(crate::Error::Invalid)
        );
        assert_eq!(
            redirect(base, b"GET", 307, "../c", 10, false),
            Err(crate::Error::Limit)
        );
    }
}
