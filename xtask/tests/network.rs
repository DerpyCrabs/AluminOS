use xtask::{network, ImageCase};
#[test]
fn network_identity_and_nonce_evidence() {
    assert_eq!(ImageCase::ALL.len(), 15);
    assert_eq!(ImageCase::Network.feature(), Some("test-network"));
    assert!(ImageCase::Network.uses_display());
    assert_eq!(ImageCase::Cxx.feature(), Some("test-cxx"));
    assert!(ImageCase::Cxx.uses_display());
    assert!(ImageCase::Cxx.uses_network());
    let path = std::path::Path::new("/fixture");
    assert_eq!(xtask::qemu_args_for_case(xtask::Arch::X86_64, path, path, path, ImageCase::Network),
        xtask::qemu_args_for_case(xtask::Arch::X86_64, path, path, path, ImageCase::Cxx));
    let nonce = "0123456789abcdef0123456789abcdef";
    let serial = format!("AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce={nonce}\nAluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n");
    let server = format!("GET /aluminos host=aluminos.test nonce={nonce}\nRESPONSE 200 nonce={nonce}\n");
    assert!(network::verify_https(&serial, &server, nonce).is_ok());
    for bad in [serial.replace(nonce, "00000000000000000000000000000000"), format!("{serial}{serial}"), serial.replace("AluminOS: HTTPS", "prefix AluminOS: HTTPS"), serial.lines().rev().collect::<Vec<_>>().join("\n") + "\n"] {
        assert!(network::verify_https(&bad, &server, nonce).is_err());
    }
    for bad in [String::new(), server.replace("200", "404"), format!("{server}{server}"), server.replace(nonce, "old")] {
        assert!(network::verify_https(&serial, &bad, nonce).is_err());
    }
    for bad in ["", "0123456789ABCDEF0123456789ABCDEF", "0123456789abcdef0123456789abcdef\n"] {
        assert!(network::verify_https(&serial, &server, bad).is_err());
    }
}

#[test]
fn fixture_modules_and_owned_cleanup() {
    use std::{fs, process::Command, time::{SystemTime, UNIX_EPOCH}};
    let directory = std::env::temp_dir().join(format!("aluminos-network-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&directory).unwrap();
    let https = directory.join("https");
    network::prepare(&https).unwrap();
    let dates = network::certificate_dates(&https).unwrap();
    assert!(dates.iter().all(|[before, after]| before < after));
    let clock = network::ClockWindow::stamp(dates).unwrap();
    clock.check(&directory.join("clock.txt"), "fixture").unwrap();
    let record = fs::read_to_string(directory.join("clock.txt")).unwrap();
    assert!(record.contains("budget-seconds=300"));
    assert!(record.contains("result=Ok(())"));
    let fat = directory.join("fat");
    fs::create_dir(&fat).unwrap();
    network::write_modules(&https, &fat).unwrap();
    assert_eq!(fs::read(fat.join("boot-time")).unwrap().len(), 8);
    assert_eq!(fs::read(fat.join("https-root.der")).unwrap(), fs::read(https.join("https-root.der")).unwrap());
    assert_eq!(fs::read(fat.join("https-nonce")).unwrap(), fs::read(https.join("https-nonce")).unwrap());
    let mut bystander = Command::new("sleep").arg("20").spawn().unwrap();
    let mut fixture = network::Fixture::start(&https).unwrap();
    let pid = fs::read_to_string(https.join("ready")).unwrap();
    assert_eq!(fixture.evidence().unwrap(), "");
    drop(fixture);
    assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
    assert!(bystander.try_wait().unwrap().is_none());
    bystander.kill().unwrap();
    bystander.wait().unwrap();
    assert!(network::Fixture::start(&https).is_err());
    fs::write(https.join("https-nonce"), "bad").unwrap();
    assert!(network::write_modules(&https, &fat).is_err());
    fs::write(https.join("https-nonce"), "0123456789abcdef0123456789abcdef").unwrap();
    fs::write(https.join("https-root.der"), vec![0; 16385]).unwrap();
    assert!(network::write_modules(&https, &fat).is_err());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn finite_clock_window_rejects_staleness_dates_and_steps() {
    use std::time::Duration as D;
    let start = D::from_millis(1_000_500);
    let dates = [[999, 1303], [900, 2000]];
    assert!(network::validate_clock_window(start, start, D::ZERO, &dates).is_ok());
    assert!(network::validate_clock_window(start, start + D::from_secs(300), D::from_secs(300), &dates).is_ok());
    for (finish, elapsed) in [(start + D::from_secs(301), D::from_secs(301)), (start + D::from_secs(13), D::from_secs(10)), (start + D::from_secs(7), D::from_secs(10)), (D::from_secs(999), D::ZERO)] {
        assert!(network::validate_clock_window(start, finish, elapsed, &dates).is_err());
    }
    for bad in [[[1001, 2000], dates[1]], [[999, 1302], dates[1]], [dates[0], [1001, 2000]], [dates[0], [900, 1000]]] {
        assert!(network::validate_clock_window(start, start, D::ZERO, &bad).is_err());
    }
}

#[test]
fn network_qmp_forbids_pause_and_unexpected_resume() {
    let cont = "{\"host-command\":{\"execute\":\"cont\",\"id\":\"start\"}}\n";
    let resume = "{\"event\":\"RESUME\"}\n";
    let ack = "{\"return\":{},\"id\":\"start\"}\n";
    let good = format!("{cont}{resume}{ack}");
    assert!(network::verify_qmp_clock(&good).is_ok());
    assert!(network::verify_qmp_clock(&format!("{cont}{ack}{resume}")).is_ok());
    let quit = "{\"host-command\":{\"execute\":\"quit\",\"id\":\"display-quit\"}}\n";
    assert!(network::verify_qmp_clock(&format!("{good}{quit}")).is_ok());
    assert!(network::verify_qmp_clock(&format!("{cont}{ack}{quit}{resume}")).is_err());
    for bad in [format!("{good}{resume}"), format!("{resume}{cont}{ack}"), format!("{cont}{ack}"), format!("{good}{cont}"), format!("{good}{{\"event\":\"STOP\"}}\n"), format!("{good}{{\"event\":\"RESET\"}}\n"), format!("{good}{{\"event\":\"MIGRATION\"}}\n"), format!("{good}garbage\n")] {
        assert!(network::verify_qmp_clock(&bad).is_err(), "{bad}");
    }
}

#[test]
fn browser_two_navigation_window_remains_finite_and_fully_covered() {
 use std::time::Duration as D;
 let start=D::from_secs(1000);let dates=[[999,1453],[900,2000]];
 assert!(network::validate_browser_clock_window(start,start+D::from_secs(450),D::from_secs(450),&dates).is_ok());
 assert!(network::validate_clock_window(start,start+D::from_secs(301),D::from_secs(301),&dates).is_err());
 for (finish,elapsed,dates) in [
  (start+D::from_secs(451),D::from_secs(451),dates),
  (start+D::from_secs(304),D::from_secs(301),dates),
  (start,D::ZERO,[[999,1303],[900,2000]]),
  (start,D::ZERO,[[999,1453],[900,1452]])] {
  assert!(network::validate_browser_clock_window(start,finish,elapsed,&dates).is_err());
 }
}

#[test]
fn worker_https_requires_matching_server_exchange_before_guest_completion() {
    let nonce = "0123456789abcdef0123456789abcdef";
    let verified = format!("AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce={nonce}\n");
    let finish = "AluminOS: SMP-FOREIGN PASS owner=1 workers=2,3 archives=unchanged\n";
    let server = format!("GET /aluminos host=aluminos.test nonce={nonce}\nRESPONSE 200 nonce={nonce}\nGET /smp-cancel host=aluminos.test nonce={nonce}\nPARTIAL /smp-cancel chunks=512 nonce={nonce}\nGET /smp-panic host=aluminos.test nonce={nonce}\nPARTIAL /smp-panic chunks=512 nonce={nonce}\n");
    let serial = format!("{verified}{finish}");
    assert!(network::verify_worker_https(&serial, &server, nonce).is_ok());
    assert!(network::verify_worker_https(&serial, &server.replace("chunks=512", "chunks=0"), nonce).is_err());
    assert!(network::verify_worker_https(&format!("{finish}{verified}"), &server, nonce).is_err());
    assert!(network::verify_worker_https(&serial, "", nonce).is_err());
    assert!(network::verify_worker_https(&serial, &server.replace(nonce, "wrong"), nonce).is_err());
    assert!(network::verify_worker_https(&format!("{verified}{serial}"), &server, nonce).is_err());
    assert!(network::verify_worker_https(&verified, &server, nonce).is_err());
}

#[test]
fn worker_clock_accepts_only_exact_acknowledged_input_without_pause() {
    use serde_json::json;
    let nonce = "0123456789abcdef0123456789abcdef";
    let prefix = "{\"host-command\":{\"execute\":\"cont\",\"id\":\"start\"}}\n{\"event\":\"RESUME\"}\n{\"return\":{},\"id\":\"start\"}\n";
    let mut inputs = String::new();
    for n in 0..xtask::input::COMMAND_COUNT {
        inputs += &format!("{}\n", json!({"host-command":xtask::input::command(n).unwrap()}));
        inputs += &format!("{}\n", json!({"return":{},"id":format!("input-action-{n}")}));
    }
    let request = format!("{}\n", json!({"worker-network":"request-pending","nonce":nonce}));
    let release = format!("{}\n", json!({"worker-network":"input-complete","nonce":nonce}));
    let transcript = format!("{prefix}{request}{inputs}{release}");
    assert!(network::verify_worker_qmp_clock(&transcript, nonce).is_ok());
    for bad in [format!("{prefix}{inputs}{request}{release}"), format!("{prefix}{request}{release}{inputs}"),
        transcript.replace(nonce, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        format!("{prefix}{request}{inputs}"), prefix.to_owned(), format!("{inputs}{prefix}"), format!("{transcript}{inputs}"),
        transcript.replace("input-action-1\"", "input-action-0\""),
        transcript.replace("\"return\":{}", "\"error\":{}"),
        format!("{transcript}{{\"event\":\"STOP\"}}\n"),
        format!("{transcript}{{\"event\":\"RESUME\"}}\n")] {
        assert!(network::verify_worker_qmp_clock(&bad, nonce).is_err(), "{bad}");
    }
}
