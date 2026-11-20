use aluminos_http::client::Error;
include!("classifier.rs");
#[test]
fn dns_failures_keep_the_existing_dns_abi_category() {
    for cause in [aluminos_network::Error::DnsFailed,aluminos_network::Error::DnsTimeout] {
        assert_eq!(error(&Error::Network(cause)),DNS,"{cause:?}");
    }
}
#[test]
fn other_network_failures_keep_connect_category() {
    use aluminos_network::Error as N;
    for cause in [N::InvalidConfig,N::InvalidEndpoint,N::InvalidTime,N::InvalidConnection,N::InvalidQuery,
        N::InvalidName,N::Capacity,N::Exhausted,N::WouldBlock,N::Closed,N::Device(aluminos_net::Error::Busy)] {
        assert_eq!(error(&Error::Network(cause)),CONNECT,"{cause:?}");
    }
}
#[test]
fn tls_and_certificate_categories_are_unchanged() {
    use aluminos_tls::Error as T;
    for cause in [T::InvalidConfig,T::InvalidName,T::Capacity,T::NotConnected,T::Closed,T::Unsupported,
        T::Internal,T::Tls(rustls::Error::General("transport failure".into()))] {
        assert_eq!(error(&Error::Tls(cause)),TLS);
    }
    assert_eq!(error(&Error::Tls(T::Tls(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)))),CERTIFICATE);
}
#[test]
fn cancellation_timeout_route_http_and_fallback_categories_are_unchanged() {
    for (cause,expected) in [(Error::Cancelled,CANCELLED),(Error::Timeout,TIMEOUT),(Error::InvalidRoute,UNSUPPORTED),
        (Error::Http(aluminos_http::Error::Unsupported),UNSUPPORTED),(Error::Http(aluminos_http::Error::Invalid),OTHER),
        (Error::Http(aluminos_http::Error::Limit),OTHER),(Error::Http(aluminos_http::Error::Incomplete),INCOMPLETE),
        (Error::Http(aluminos_http::Error::Failed),OTHER),(Error::Capacity,OTHER),(Error::Exhausted,OTHER),
        (Error::InvalidLimits,OTHER),(Error::InvalidTime,OTHER)] {
        assert_eq!(error(&cause),expected,"{cause:?}");
    }
}
