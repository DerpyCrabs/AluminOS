//! Translate browser URL and credential inputs into a native WebSocket request.
use crate::{Error, ParsedOrigin};
use alloc::{string::String, vec::Vec};
use aluminos_http::{Header, worker::WsRequest};

pub fn request(
    url: String,
    origin: Option<String>,
    protocols: Vec<String>,
    extensions: &[String],
    headers: Vec<Header>,
    include_credentials: bool,
) -> Result<(ParsedOrigin, WsRequest), Error> {
    if !extensions.is_empty()
        || !url
            .bytes()
            .all(|b| (33..=126).contains(&b) && !matches!(b, b'\\' | b'#'))
    {
        return Err(Error::Unsupported);
    }
    let (scheme, rest) = url.split_once("://").ok_or(Error::Unsupported)?;
    let secure = match scheme {
        "ws" => false,
        "wss" => true,
        _ => return Err(Error::Unsupported),
    };
    let (authority, resource) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let (host, explicit_port) = match authority.split_once(':') {
        Some((host, digits))
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (
                host,
                Some(digits.parse::<u16>().map_err(|_| Error::Unsupported)?),
            )
        }
        Some(_) => return Err(Error::Unsupported),
        None => (authority, None),
    };
    if host.parse::<core::net::Ipv4Addr>().is_err() {
        aluminos_http::origin::HttpsOrigin::parse_authority(host)
            .map_err(|_| Error::Unsupported)?;
    }
    let port = explicit_port.unwrap_or(if secure { 443 } else { 80 });
    if port == 0 {
        return Err(Error::Unsupported);
    }
    let mut path = String::new();
    path.try_reserve(resource.len() + 1)
        .map_err(|_| Error::Other)?;
    if !resource.starts_with('/') {
        path.push('/');
    }
    path.push_str(resource);
    let route = ParsedOrigin {
        server_name: host.into(),
        authority: authority.as_bytes().into(),
        port,
        secure,
    };
    let (credentials, headers) = headers.into_iter().partition::<Vec<_>, _>(|h| {
        h.name.eq_ignore_ascii_case(b"cookie") || h.name.eq_ignore_ascii_case(b"authorization")
    });
    let request = WsRequest {
        url,
        host: route.server_name.clone(),
        port,
        path,
        secure,
        origin,
        protocols,
        headers,
        credentials: if include_credentials {
            credentials
        } else {
            Vec::new()
        },
        limits: Default::default(),
    };
    Ok((route, request))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_query_and_scopes_credentials() {
        let header = Header {
            name: b"Cookie".to_vec(),
            value: b"a=b".to_vec(),
        };
        let (route, ws) = request(
            "ws://127.0.0.1?x".into(),
            None,
            Vec::new(),
            &[],
            alloc::vec![header],
            false,
        )
        .unwrap();
        assert_eq!(route.port, 80);
        assert_eq!(ws.path, "/?x");
        assert!(ws.headers.is_empty() && ws.credentials.is_empty());
    }
    #[test]
    fn rejects_fragments_and_unsupported_extensions() {
        for (url, extensions) in [
            ("wss://example.test/a#b", Vec::new()),
            (
                "ws://example.test/",
                alloc::vec![String::from("permessage-deflate")],
            ),
        ] {
            assert!(request(url.into(), None, Vec::new(), &extensions, Vec::new(), true).is_err());
        }
    }
}
