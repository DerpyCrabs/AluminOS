use xtask::{browser::classify_speedometer_diagnostic,memory_probe::ImageCase,network,launch,Arch};
use std::path::Path;
#[test]
fn speedometer_inherits_exact_arm_diagnostic_profile() {
    let case=ImageCase::BrowserSpeedometer;
    assert_eq!(case.id(),"browser-speedometer");assert_eq!(case.feature(),Some("test-browser-speedometer"));
    assert!(case.is_browser() && case.is_diagnostic_browser() && case.uses_network() && case.uses_display());
    let args=xtask::qemu_args_for_case(Arch::Aarch64,Path::new("/fat"),Path::new("/code"),Path::new("/vars"),case);
    assert_eq!(args,xtask::qemu_args_for_case(Arch::Aarch64,Path::new("/fat"),Path::new("/code"),Path::new("/vars"),ImageCase::BrowserGoogle));
    assert!(launch::validate_network_for_case(Arch::Aarch64,case,&args).is_ok());
    assert_eq!(launch::network_contract_for_case(Arch::Aarch64,case),launch::network_contract_for_case(Arch::Aarch64,ImageCase::BrowserGoogle));
    assert!(launch::validate_network_for_case(Arch::X86_64,case,&args).is_err());
}
#[test]
fn speedometer_requires_full_ready_identity_and_never_accepts_benchmark() {
    let mut ready=serde_json::json!({"pid":123,"root":network::SPEEDOMETER_ROOT,"revision":network::SPEEDOMETER_REVISION,"manifest_sha256":network::SPEEDOMETER_MANIFEST,"files":563,"bind":"127.0.0.1:8443","max_clients":4,"timeout_seconds":10});
    ready["shared_files"]=serde_json::json!(1);
    ready["shared_manifest_sha256"]=serde_json::json!(network::SPEEDOMETER_SHARED_MANIFEST);
    assert!(network::speedometer_ready(&ready,123));assert!(!network::speedometer_ready(&ready,124));
    for field in ["root","revision","manifest_sha256","files","bind","max_clients","timeout_seconds","shared_files","shared_manifest_sha256"] {
        let old=ready[field].take();ready[field]=serde_json::json!("wrong");assert!(!network::speedometer_ready(&ready,123));ready[field]=old;
    }
    assert_eq!(network::SPEEDOMETER_URL,"https://aluminos.test/speedometer/");
    for serial in ["", "HTTP200\n", "screenshot=nonempty\n", "#summary.valid result-number=999\n", "AluminOS: BROWSER fatal"] {
        assert!(classify_speedometer_diagnostic(serial).unwrap_err().starts_with("unverified:"));
    }
}
#[test]
#[ignore = "requires prepared official pinned root and free loopback8443; run explicitly on Spark1"]
fn speedometer_owned_static_server_authenticates_serves_and_reaps() {
    let directory=std::env::temp_dir().join(format!("aluminos-speedometer-server-{}",std::process::id()));
    assert!(!directory.exists());network::prepare(&directory).unwrap();
    let script=Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("toolchains/speedometer-2.0/server.py");
    let child=network::Fixture::start_speedometer(&script,&directory).unwrap();
    let ready:serde_json::Value=serde_json::from_slice(&std::fs::read(directory.join("speedometer-verification.json")).unwrap()).unwrap();
    assert_eq!(ready["files"],563);
    let code=r#"import http.client,ssl,sys,hashlib,json
from pathlib import Path
p=Path(sys.argv[1]); context=ssl.create_default_context(cafile=str(p/'ca.pem')); context.check_hostname=False
c=http.client.HTTPSConnection('127.0.0.1',8443,context=context,timeout=5)
c.request('GET','/speedometer/',headers={'Host':'aluminos.test'})
r=c.getresponse(); data=r.read(); assert r.status==200; c.close()
pins=dict((line.split('  ',1)[1],line.split('  ',1)[0]) for line in (p/'files.sha256').read_text().splitlines())
assert hashlib.sha256(data).hexdigest()==pins['index.html']
print('Official pinned index200/hash verified; no guest or benchmark run')
"#;
    assert!(std::process::Command::new("python3").args(["-c",code]).arg(&directory).status().unwrap().success());
    drop(child);
    assert!(std::net::TcpStream::connect("127.0.0.1:8443").is_err());
    std::fs::remove_dir_all(directory).unwrap();
}

// Explicitly synthetic structural parser fixtures. These unit values are never
// benchmark evidence, scores, a guest run or an acceptance claim.
fn synthetic_result() -> serde_json::Value {
    use serde_json::json;
    let mut suites=serde_json::Map::new();
    for (name,deletion) in xtask::browser::SPEEDOMETER20_SUITES {
        let mut steps=serde_json::Map::new();
        for name in ["Adding100Items","CompletingAllItems",deletion] {
            steps.insert(name.into(),json!({"tests":{"Sync":0,"Async":0},"total":0}));
        }
        suites.insert(name.into(),json!({"tests":steps,"total":0}));
    }
    let iteration=json!({"tests":suites,"total":1,"mean":1,"geomean":1,"score":1});
    json!({"version":"2.0","title":"SYNTHETIC UNIT FIXTURE — not a benchmark result",
        "url":"https://aluminos.test/speedometer/","readyState":"complete","summaryClass":"selected",
        "resultNumber":"1.000e+0","confidence":"","resultsWithStatistics":"synthetic",
        "measuredValues":vec![iteration;10],"observations":{"query":"","viewportWidth":960,
            "viewportHeight":668,"devicePixelRatio":1,"iterationCount":10,"suitesCount":16,
            "stepCount":480,"finishedTestCount":480,"displayUnit":"runs/min"}})
}
fn synthetic_report(json:&str)->String {
    format!("AluminOS: BROWSER native observation kind=1 ns=123 bytes={} json={}\n",json.len(),json)
}
#[test]
fn synthetic_result_parser_preserves_original_utf8_json_and_requires_newline() {
    use xtask::browser::capture_speedometer20_result as capture;
    let json=serde_json::to_string_pretty(&synthetic_result()).unwrap().replace('\n'," ");
    let report=synthetic_report(&json);
    assert_eq!(capture(&report).unwrap(),Some(json.clone()));
    assert_eq!(capture(report.trim_end_matches('\n')).unwrap(),None);
    assert_eq!(capture("pending\nobservation kind=0 ns=1 bytes=2 json={}\n").unwrap(),None);
    assert!(capture(&(report.clone()+&report)).is_err());
    assert!(capture(&report.replacen("bytes=", "bytes=1",1)).is_err());
    assert!(capture("observation kind=1 ns=1 bytes=1048577 json={}\n").is_err());
    assert!(capture("observation kind=1 ns=1 bytes=1 json={\n").is_err());
    assert!(capture("observation kind=1 status=2 required=0\n").is_err());
    let mut oversized=synthetic_result();oversized["title"]=serde_json::json!("x".repeat(1024*1024));
    assert!(capture(&synthetic_report(&oversized.to_string())).is_err());
    let duplicate=json.replacen('{', "{\"version\":\"3.1\",",1);
    assert!(capture(&synthetic_report(&duplicate)).is_err());
    let escaped_duplicate=json.replacen('{', "{\"ver\\u0073ion\":\"2.0\",",1);
    assert!(capture(&synthetic_report(&escaped_duplicate)).is_err());
    let overflow=json.replacen("\"score\": 1", "\"score\": 1e999", 1);
    assert_ne!(overflow,json);assert!(capture(&synthetic_report(&overflow)).is_err());
}
#[test]
fn synthetic_result_parser_rejects_incomplete_or_wrong_official_schema() {
    use xtask::browser::capture_speedometer20_result as capture;
    let base=synthetic_result();
    let reject=|value:serde_json::Value|assert!(capture(&synthetic_report(&value.to_string())).is_err());
    for (field,bad) in [("version",serde_json::json!("3.1")),("url",serde_json::json!("https://aluminos.test/speedometer/?suite=one")),("summaryClass",serde_json::json!("")),("resultNumber",serde_json::json!("NaN")),("resultNumber",serde_json::json!("0")),("resultNumber",serde_json::json!("+1")),("resultNumber",serde_json::json!("1e999"))] {let mut v=base.clone();v[field]=bad;reject(v);}
    for (field,bad) in [("iterationCount",serde_json::json!(9)),("suitesCount",serde_json::json!(15)),("stepCount",serde_json::json!(479)),("finishedTestCount",serde_json::json!(479)),("displayUnit",serde_json::json!("ms")),("viewportWidth",serde_json::json!(849)),("viewportHeight",serde_json::json!(649))] {let mut v=base.clone();v["observations"][field]=bad;reject(v);}
    let mut v=base.clone();v["measuredValues"].as_array_mut().unwrap().pop();reject(v);
    for field in ["total","score","mean","geomean"] {let mut v=base.clone();v["measuredValues"][0][field]=serde_json::json!(0);reject(v);}
    let suite="VanillaJS-TodoMVC";
    let mut v=base.clone();v["measuredValues"][0]["tests"].as_object_mut().unwrap().remove(suite);reject(v);
    let mut v=base.clone();let object=v["measuredValues"][0]["tests"].as_object_mut().unwrap();let record=object.remove(suite).unwrap();object.insert("FlightJS-MailClient".into(),record);reject(v);
    let mut v=base.clone();v["measuredValues"][0]["tests"][suite]["tests"].as_object_mut().unwrap().remove("DeletingAllItems");reject(v);
    for field in ["Sync","Async"] {let mut v=base.clone();v["measuredValues"][0]["tests"][suite]["tests"]["Adding100Items"]["tests"][field]=serde_json::json!(-1);reject(v);}
    let mut v=base.clone();v["measuredValues"][0]["tests"][suite]["tests"]["Adding100Items"]["total"]=serde_json::Value::Null;reject(v);
}
