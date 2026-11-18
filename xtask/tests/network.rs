use xtask::{network, ImageCase};
#[test]
#[ignore = "explicit retained x86 SMP Browser evidence; no guest execution"]
fn retained_x86_smp_browser_revalidation() {
    let directory=std::path::PathBuf::from(std::env::var_os("ALUMINOS_RETAINED_X86_BROWSER").expect("retained guest path"));
    let read=|name:&str|std::fs::read_to_string(directory.join(name)).unwrap();
    let serial=read("serial.log");
    xtask::smp::validate_x86_browser(&serial).unwrap();
    xtask::browser::verify_qmp_clock(&read("qmp.jsonl")).unwrap();
    xtask::browser::verify_https(&serial,&read("https/requests.log"),read("https/https-nonce").trim()).unwrap();
    let result=read("result.txt");
    for evidence in ["exit=Some(0)\ntimeout=false\n","shutdowns: [\"host-qmp-quit\"], rejected_event: false",
        "commands_acknowledged: 108, final_checked: true","preedit_checked: true, pinyin_checked: true","result=Ok(Pass)"] {
        assert!(result.contains(evidence),"{evidence}");
    }
}
#[test]
#[ignore = "explicit retained Spark guest evidence; no guest execution"]
fn retained_stress_guest_revalidation() {
    let directory = std::path::PathBuf::from(std::env::var_os("ALUMINOS_RETAINED_STRESS").expect("retained guest path"));
    let read = |name: &str| std::fs::read_to_string(directory.join(name)).unwrap();
    let serial = read("serial.log");
    xtask::smp::validate_http_stress(&serial).unwrap();
    network::verify_qmp_clock(&read("qmp.jsonl")).unwrap();
    network::verify_stress_https(&serial, &read("https/requests.log"), read("https/https-nonce").trim()).unwrap();
    let result = read("result.txt");
    assert!(result.contains("exit=Some(0)\ntimeout=false\n"));
    assert!(result.contains("shutdowns: [\"guest-shutdown\"], rejected_event: false"));
}
#[test]
fn network_identity_and_nonce_evidence() {
    assert_eq!(ImageCase::ALL.len(), 16);
    assert_eq!(ImageCase::Network.feature(), Some("test-network"));
    assert!(ImageCase::Network.uses_display());
    assert_eq!(ImageCase::Cxx.feature(), Some("test-cxx"));
    assert!(ImageCase::Cxx.uses_display());
    assert!(ImageCase::Cxx.uses_network());
    let path = std::path::Path::new("/fixture");
    let mut expected = xtask::qemu_args_for_case(xtask::Arch::X86_64, path, path, path, ImageCase::Network);
    let memory = expected.iter().position(|arg| arg == "-m").unwrap() + 1;
    assert_eq!(expected[memory], "512M");
    expected[memory] = "1024M".into(); // The C++ runtime reserves larger thread stacks.
    assert_eq!(xtask::qemu_args_for_case(xtask::Arch::X86_64, path, path, path, ImageCase::Cxx), expected);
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
    let query = "{\"host-command\":{\"execute\":\"query-cpus-fast\",\"id\":\"pin-cpus\"}}\n";
    let cpus = "{\"return\":[{\"cpu-index\":0,\"thread-id\":123}],\"id\":\"pin-cpus\"}\n";
    assert!(network::verify_qmp_clock(&format!("{query}{cpus}{good}")).is_ok());
    for bad in [format!("{query}{good}"), format!("{cpus}{good}"),
        format!("{query}{cpus}{query}{good}"), format!("{query}{cpus}{cpus}{good}"),
        format!("{good}{query}{cpus}"), format!("{query}{{\"id\":\"pin-cpus\",\"error\":{{}}}}\n{good}"),
        format!("{query}{{\"id\":\"pin-cpus\",\"return\":[]}}\n{good}")] {
        assert!(network::verify_qmp_clock(&bad).is_err(), "{bad}");
    }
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


#[test]
fn stress_requires_actual_complete_and_cancelled_fixture_exchanges() {
    let nonce="0123456789abcdef0123456789abcdef";
    let serial=format!("AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce={nonce}\nAluminOS: SMP-HTTP-OWNER PASS worker=2 owner=0 headers=1 bytes=54 finish=1 nested=true\n");
    let baseline=format!("GET /aluminos host=aluminos.test nonce={nonce}\nRESPONSE 200 nonce={nonce}\n");
    let complete=format!("GET /stress host=aluminos.test nonce={nonce}\nSTRESS RESPONSE 200 nonce={nonce}\n");
    let cancel=format!("GET /stress-cancel host=aluminos.test nonce={nonce}\nPARTIAL /stress-cancel chunks=512 nonce={nonce}\n");
    let valid=baseline.clone()+&complete.repeat(8971)+&cancel.repeat(997);
    assert!(xtask::network::verify_stress_https(&serial,&valid,nonce).is_ok());
    for invalid in [baseline.clone(),baseline+&complete.repeat(8971)+&cancel.repeat(996),valid.clone()+&cancel,valid.replace(nonce,"wrong-nonce")] {
        assert!(xtask::network::verify_stress_https(&serial,&invalid,nonce).is_err());
    }
}

#[test]
fn audio_fixture_uses_selected_source_and_ignores_unrelated_proxy() {
    use std::{fs,process::Command,time::{SystemTime,UNIX_EPOCH}};
    let directory=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("target/audio-fixture-admission")
        .join(format!("{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(directory.parent().unwrap()).unwrap();
    network::prepare(&directory).unwrap();
    let codec=std::env::var("ALUMINOS_AUDIO_CODEC").unwrap_or_else(|_|"wav".into());
    if !matches!(codec.as_str(),"wav"|"flac") {
        assert!(network::Fixture::start_audio(&directory).is_err());
        assert!(!directory.join("ready").exists());return;
    }
    let _fixture=network::Fixture::start_audio(&directory).unwrap();
    assert_eq!(fs::read_to_string(directory.join("audio-codec")).unwrap(),format!("{codec}\n"));
    assert_eq!(fs::read(directory.join("native-tone.flac")).unwrap(),include_bytes!("../fixtures/native-tone.flac"));
    let client=r#"
import http.client,socket,ssl,sys
from pathlib import Path
root=Path(sys.argv[1]);codec=sys.argv[2]
trust=ssl.create_default_context(cafile=str(root/'ca.pem'))
with socket.create_connection(('127.0.0.1',18443),timeout=3) as raw:
 with trust.wrap_socket(raw,server_hostname='aluminos.test') as tls:
  tls.sendall(b'GET /native-audio HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n')
  response=http.client.HTTPResponse(tls);response.begin()
  assert response.status==200 and f'/native-tone.{codec}'.encode() in response.read()
"#;
    assert!(Command::new("python3").args(["-c",client]).arg(&directory).arg(codec).status().unwrap().success());
}
