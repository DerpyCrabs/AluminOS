use xtask::browser::{classify_google_diagnostic,google_fatal};
#[test]
fn google_diagnostic_does_not_accept_http_or_nonempty_capture() {
    for serial in ["", "AluminOS: BROWSER entry-result=0 startup=ready\n", "AluminOS: browser-response id=1 headers=200 fields=5\nAluminOS: browser-response id=1 bytes=2782\nAluminOS: browser-response id=1 finish=0\n", "Google search shown\nscreenshot=nonempty\n"] {
        assert!(classify_google_diagnostic(serial).unwrap_err().starts_with("unverified:"));
        assert!(!google_fatal(serial));
    }
}
#[test]
fn google_diagnostic_detects_failure_without_fixture_ready() {
    for marker in ["AluminOS: BROWSER fatal", "Stack smashing detected!", "kernel panicked at", "native-services fatal"] {
        assert!(google_fatal(marker));
        assert!(classify_google_diagnostic(marker).unwrap_err().contains("failed"));
    }
}
