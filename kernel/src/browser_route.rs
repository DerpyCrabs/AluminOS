//! Browser origins select ordinary DNS routes, independent of diagnostic profiles.
use aluminos_browser_services::ParsedOrigin;
use aluminos_http::{client::Route, worker::Destination};

pub(crate) fn destination(origin: ParsedOrigin, fixture: &Route) -> (Destination, bool) {
    // Only the exact fixture authority selects its boot-authenticated port map
    // and private root. Public names retain their own TLS name and Host header.
    if origin.server_name == "aluminos.test" && origin.authority == b"aluminos.test" {
        (Destination::Resolved(Route { server_name: fixture.server_name.clone(),
            authority: fixture.authority.clone(), endpoint: fixture.endpoint }), true)
    } else {
        (Destination::Resolve { server_name: origin.server_name, authority: origin.authority,
            port: origin.port, dns_server: [10, 0, 2, 3] }, false)
    }
}
