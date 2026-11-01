use serde_json::{Value,json};
use xtask::{clock_evidence::verify,x86_wall_clock::BUNDLE};
#[path="fixtures/kvm_clock_args.rs"]mod fixed;
fn fixture()->Value {
 let start=1_000_000_000_000u64;let line=|delta:u64,reason:u8|format!("AluminOS-kvm-wall-clock source=kvm-clock-pairing status=0 unix-ns={} paired-ns={} received-ns={} origin-ns=7000000000 reason={reason}",start+delta,7_000_000_000+delta,7_000_000_001+delta);
 let first=line(25_000_000,1);let last=line(450_025_000_000,2);let end1=first.len()as u64+1;let end2=end1+last.len()as u64+1;
 let mut reads=Vec::new();
 reads.push(json!({"begin":0,"end":0,"size":0,"before_ns":start,"after_ns":start+1,"mono_before_ns":0,"mono_after_ns":1,"identity":[1,2],"producer":null}));
 for i in 1..=477u64 {let t=50_000_000+(i-1)*1_000_000_000;let begin=if i==1{0}else if i<=451{end1}else{end2};let end=if i>=451{end2}else{end1};reads.push(json!({"begin":begin,"end":end,"size":end,"before_ns":start+t,"after_ns":start+t+1_000_000,"mono_before_ns":t,"mono_after_ns":t+1_000_000,"identity":[1,2],"producer":[7,"start",1,2,3,4,"hash"]}));}
 let observations=json!([{"begin":0,"end":end1,"line":first,"before_ns":start,"after_ns":start+51_000_000,"mono_before_ns":0,"mono_after_ns":51_000_000,"lower_poll":0,"upper_poll":1},{"begin":end1,"end":end2,"line":last,"before_ns":start+449_050_000_000u64,"after_ns":start+450_051_000_000u64,"mono_before_ns":449_050_000_000u64,"mono_after_ns":450_051_000_000u64,"lower_poll":450,"upper_poll":451}]);
 json!({"phase":"final","policy":"fresh-kvm-pairing-v1","start_ns":start,"finish_ns":start+477_000_000_000u64,"elapsed_ns":477_000_000_000u64,"dates":[[900,2000],[900,2000]],"argv":fixed::argv(),"bundle":BUNDLE,"reads":reads,"observations":observations})
}
#[test]fn actual_read_coverage_is_mandatory(){let v=fixture();assert_eq!(verify(&v).unwrap()["qualified"],true);
 for mutation in 0..8{let mut bad=v.clone();match mutation{0=>bad["reads"][0]["size"]=json!(1),1=>bad["reads"][20]["mono_after_ns"]=json!(99_000_000_000u64),2=>bad["reads"][20]["identity"]=json!([1,3]),3=>bad["reads"][20]["producer"]=json!(["changed"]),4=>bad["observations"][1]["lower_poll"]=json!(449),5=>bad["observations"][1]["begin"]=json!(0),6=>bad["observations"][1]["mono_after_ns"]=json!(999),7=>bad["reads"][20]["begin"]=json!(1),_=>unreachable!()};assert!(verify(&bad).is_err(),"mutation{mutation}");}}
#[test]fn legacy_450_and_initial_admission_remain_separate(){let mut v=fixture();v["policy"]=json!("legacy-browser-450");assert!(verify(&v).is_err());v["finish_ns"]=json!(1_450_000_000_000u64);v["elapsed_ns"]=json!(450_000_000_000u64);verify(&v).unwrap();v["phase"]=json!("initial-admission");v["finish_ns"]=v["start_ns"].clone();v["elapsed_ns"]=json!(0);let r=verify(&v).unwrap();assert_eq!(r["qualified"],false);assert_eq!(r["initial_admitted"],true);v["policy"]=json!("fresh-kvm-pairing-v1");verify(&v).unwrap();v["phase"]=json!("waive");assert!(verify(&v).is_err());}
#[test]fn missing_actual_boundary_or_source_status_rejects(){let mut v=fixture();v["observations"].as_array_mut().unwrap().pop();assert!(verify(&v).is_err());let mut v=fixture();v["observations"][1]["line"]=json!(v["observations"][1]["line"].as_str().unwrap().replace("status=0","status=95"));assert!(verify(&v).is_err());}
#[test]fn stopped_observer_history_cannot_qualify_later_finish(){let mut v=fixture();v["reads"].as_array_mut().unwrap().truncate(452);assert!(verify(&v).is_err(),"27-second unobserved tail must reject");}
#[test]fn final_read_slack_is_inclusive_and_cannot_follow_finish(){
 let mut v=fixture();let last=v["reads"].as_array().unwrap().last().unwrap()["after_ns"].as_u64().unwrap();
 let start=v["start_ns"].as_u64().unwrap();
 for(slack,accepted)in[(2_000_000_000u64,true),(2_000_000_001,false)]{v["finish_ns"]=json!(last+slack);v["elapsed_ns"]=json!(last+slack-start);assert_eq!(verify(&v).is_ok(),accepted);}
 v["finish_ns"]=json!(last-1);v["elapsed_ns"]=json!(last-1-start);assert!(verify(&v).is_err());
}
