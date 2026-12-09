//! Browser origins select ordinary DNS routes, independent of diagnostic profiles.
use aluminos_browser_services::ParsedOrigin;
use aluminos_http::{client::Route, worker::Destination};

/// The trusted boot route may point at a VM gateway or a physical LAN peer.
pub(crate) fn valid_fixture(route: &Route) -> bool {
    route.server_name == "aluminos.test" && route.authority == b"aluminos.test"
        && route.endpoint.address != [0; 4] && route.endpoint.port != 0
}

pub(crate) fn destination(origin: ParsedOrigin, fixture: &Route) -> (Destination, bool) {
    // Only the exact fixture authorities select the boot-authenticated port map
    // and private root. Public names retain their own TLS name and Host header.
    if origin.secure
        && matches!(origin.server_name.as_str(), "aluminos.test" | "derpbird-pane.test")
        && origin.authority == origin.server_name.as_bytes()
    {
        (Destination::Resolved(Route { server_name: origin.server_name,
            authority: origin.authority, endpoint: fixture.endpoint }), true)
    } else if origin.secure {
        (Destination::Resolve { server_name: origin.server_name, authority: origin.authority,
            port: origin.port, dns_server: crate::browser_http::active_dns_server() }, false)
    } else {
        (Destination::ResolvePlain { server_name: origin.server_name, authority: origin.authority,
            port: origin.port, dns_server: crate::browser_http::active_dns_server() }, false)
    }
}
