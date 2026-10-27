//! Mapping microbenchmark evidence, deliberately separate from browser acceptance.
pub const BEGIN: &str = "AluminOS: MAPPING-BENCHMARK BEGIN v=1 eager-zero=true permission-faults=not-tested sizes=4 live-cases=3 warmup=3 measured=21 operations=7";
pub fn validate(serial: &str) -> Result<(), String> {
    if !serial.ends_with('\n') || serial.contains("FAIL") || serial.contains("BROWSER entry-result") {
        return Err("mapping benchmark failed, truncated, or entered browser".into());
    }
    let lines: Vec<_> = serial.lines().collect();
    let find = |marker: &str| -> Result<usize, String> {
        let positions: Vec<_> = lines.iter().enumerate().filter(|(_, l)| **l == marker).map(|(i, _)| i).collect();
        if positions.len() != 1 { return Err(format!("missing/duplicate {marker}")); }
        Ok(positions[0])
    };
    let begin = find(BEGIN)?;
    let end = find("AluminOS: MAPPING-BENCHMARK PASS")?;
    let pass = find("AluminOS: TEST PASS")?;
    if begin >= end || end >= pass {return Err("mapping evidence order".into());}
    let memory_begin=lines.iter().position(|line|line.starts_with("AluminOS: MEMORY-PRIMITIVES BEGIN"));
    let mapping_end=memory_begin.unwrap_or(end);
    if let Some(memory_begin)=memory_begin {
        let marker="AluminOS: MEMORY-PRIMITIVES BEGIN v=1 guard-pages=true warmup=3 measured=21";
        if find(marker)?!=memory_begin {return Err("memory primitive begin".into());}
        let memory_end=find("AluminOS: MEMORY-PRIMITIVES PASS v=1")?;
        if memory_begin<=begin || memory_begin>=memory_end || memory_end>=end {return Err("memory evidence order".into());}
        let rows:Vec<_>=lines[memory_begin+1..memory_end].iter().filter(|line|line.starts_with('{')).collect();
        if rows.len()!=6*3*3*24 {return Err("incomplete memory primitive matrix".into());}
        let mut rows=rows.into_iter();
        for bytes in [64,256,4096,65536,1048576,16777216] {for (so,doff) in [(0,0),(1,0),(1,3)] {
            for name in ["memcpy","memmove","candidate"] {for trial in -3..21 {
                let row:serde_json::Value=serde_json::from_str(rows.next().unwrap()).map_err(|e|e.to_string())?;
                if row.as_object().is_none_or(|o|o.len()!=8) || row["benchmark"]!="memory-primitives-v1"
                    || row["bytes"]!=bytes || row["source_offset"]!=so || row["destination_offset"]!=doff
                    || row["implementation"]!=name || row["trial"]!=trial || row["iterations"]!=(16777216/bytes).min(4096)
                    || row["ns"].as_u64().is_none() {return Err("invalid memory primitive trial".into());}
            }}
        }}
    }
    if let Some(fill_begin)=lines.iter().position(|line|line.starts_with("AluminOS: MEMORY-FILL BEGIN")) {
        let version=if lines[fill_begin].contains("v=2 ") {2} else {1};
        let marker=format!("AluminOS: MEMORY-FILL BEGIN v={version} guard-pages=true warmup=3 measured=21");
        let fill_end=find(&format!("AluminOS: MEMORY-FILL PASS v={version}"))?;
        let copy_end=find("AluminOS: MEMORY-PRIMITIVES PASS v=1")?;
        if find(&marker)?!=fill_begin || copy_end>=fill_begin || fill_begin>=fill_end || fill_end>=end {
            return Err("fill evidence order".into());
        }
        let rows:Vec<_>=lines[fill_begin+1..fill_end].iter().filter(|line|line.starts_with('{')).collect();
        let names:&[&str]=if version==2 {&["memset","candidate"]} else {&["memset"]};
        if rows.len()!=6*3*2*24*names.len() {return Err("incomplete fill matrix".into());}
        let mut rows=rows.into_iter();
        for bytes in [64,256,4096,65536,1048576,16777216] {for offset in [0,1,3] {
            for value in [0,165] {for name in names {for trial in -3..21 {
                let row:serde_json::Value=serde_json::from_str(rows.next().unwrap()).map_err(|e|e.to_string())?;
                if row.as_object().is_none_or(|o|o.len()!=8) || row["benchmark"]!="memory-fill-v1"
                    || row["bytes"]!=bytes || row["destination_offset"]!=offset || row["value"]!=value
                    || row["implementation"]!=*name || row["trial"]!=trial
                    || row["iterations"]!=(16777216/bytes).min(4096) || row["ns"].as_u64().is_none() {
                    return Err("invalid fill trial".into());
                }
            }}}
        }}
    }
    let records: Vec<_> = lines[begin+1..mapping_end].iter().filter(|l| l.starts_with('{')).collect();
    if records.len() != 4 * 3 * 24 * 7 { return Err("incomplete mapping trial matrix".into()); }
    let mut records = records.into_iter();
    for bytes in [4096, 65536, 1048576, 16777216] {
        for live in [1, 64, 512] {
            for trial in -3..21 {
                for operation in ["eager_map", "materialize", "protect_ro", "protect_rw", "release", "allocate_materialize_release", "allocate_full_zero_verify_release"] {
                    let row: serde_json::Value = serde_json::from_str(records.next().unwrap()).map_err(|e| e.to_string())?;
                    let object = row.as_object().ok_or("mapping record must be object")?;
                    if object.len() != 6 || row["benchmark"] != "native-mapping-v1" || row["bytes"] != bytes
                        || row["live"] != live || row["trial"] != trial || row["operation"] != operation
                        || row["ns"].as_u64().is_none() {
                        return Err("invalid or reordered mapping trial".into());
                    }
                }
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn transcript() -> String {
        let mut s = format!("{BEGIN}\n");
        for bytes in [4096,65536,1048576,16777216] {for live in [1,64,512] {for trial in -3..21 {
            for operation in ["eager_map","materialize","protect_ro","protect_rw","release","allocate_materialize_release","allocate_full_zero_verify_release"] {
                s.push_str(&format!("{{\"benchmark\":\"native-mapping-v1\",\"bytes\":{bytes},\"live\":{live},\"trial\":{trial},\"operation\":\"{operation}\",\"ns\":1}}\n"));
            }
        }}}
        s.push_str("AluminOS: MAPPING-BENCHMARK PASS\nAluminOS: TEST PASS\n");s
    }
    #[test] fn complete_bounded_matrix() {let s=transcript();assert_eq!(validate(&s),Ok(()));assert_eq!(validate(&s.replace('\n',"\r\n")),Ok(()));}
    #[test] fn rejects_missing_reordered_or_browser_records() {
        let s=transcript();
        for changed in [s.replacen("\"trial\":-3","\"trial\":-2",1),s.replacen("\"ns\":1","\"ns\":-1",1),s.replace("MAPPING-BENCHMARK PASS","MAPPING-BENCHMARK FAIL"),format!("{s}AluminOS: BROWSER entry-result=0\n"),s[..s.len()-1].into()] {assert!(validate(&changed).is_err());}
        let line=s.lines().find(|l|l.starts_with('{')).unwrap();assert!(validate(&s.replacen(&format!("{line}\n"),"",1)).is_err());
    }
    #[test]
    fn combined_memory_matrix_and_corruption() {
        let mut memory=String::from("AluminOS: MEMORY-PRIMITIVES BEGIN v=1 guard-pages=true warmup=3 measured=21\n");
        for bytes in [64,256,4096,65536,1048576,16777216] {
            for (source_offset,destination_offset) in [(0,0),(1,0),(1,3)] {
                for implementation in ["memcpy","memmove","candidate"] {for trial in -3..21 {
                    let row=serde_json::json!({"benchmark":"memory-primitives-v1","bytes":bytes,
                        "source_offset":source_offset,"destination_offset":destination_offset,
                        "implementation":implementation,"trial":trial,"iterations":(16777216/bytes).min(4096),"ns":1});
                    memory.push_str(&format!("{row}\n"));
                }}
            }
        }
        memory.push_str("AluminOS: MEMORY-PRIMITIVES PASS v=1\n");
        let combined=transcript().replace("AluminOS: MAPPING-BENCHMARK PASS",&(memory.clone()+"AluminOS: MAPPING-BENCHMARK PASS"));
        assert_eq!(validate(&combined),Ok(()));
        let mut fill=String::from("AluminOS: MEMORY-FILL BEGIN v=1 guard-pages=true warmup=3 measured=21\n");
        for bytes in [64,256,4096,65536,1048576,16777216] {for destination_offset in [0,1,3] {
            for value in [0,165] {for trial in -3..21 {
                let row=serde_json::json!({"benchmark":"memory-fill-v1","implementation":"memset","bytes":bytes,
                    "destination_offset":destination_offset,"value":value,"trial":trial,"iterations":(16777216/bytes).min(4096),"ns":1});
                fill.push_str(&format!("{row}\n"));
            }}
        }}
        fill.push_str("AluminOS: MEMORY-FILL PASS v=1\n");
        let all=combined.replace("AluminOS: MAPPING-BENCHMARK PASS",&(fill+"AluminOS: MAPPING-BENCHMARK PASS"));
        assert_eq!(validate(&all),Ok(()));
        assert!(validate(&all.replace("\"value\":165","\"value\":166")).is_err());
        assert!(validate(&all.replace("AluminOS: MEMORY-FILL PASS v=1\n","")).is_err());

        let first=memory.lines().find(|line|line.starts_with('{')).unwrap();
        assert!(validate(&combined.replacen(&format!("{first}\n"),"",1)).is_err());
        assert!(validate(&combined.replace("\"implementation\":\"memmove\"","\"implementation\":\"memcpy\"")).is_err());
        assert!(validate(&combined.replace("MEMORY-PRIMITIVES PASS v=1","MEMORY-PRIMITIVES PASS v=2")).is_err());
    }

    #[test]
    #[ignore = "requires ALUMINOS_MAPPING_EVIDENCE pointing to retained guest serial"]
    fn retained_guest_transcript() {
        let path=std::env::var("ALUMINOS_MAPPING_EVIDENCE").expect("retained guest path");
        let serial=std::fs::read_to_string(path).expect("retained guest serial");
        assert_eq!(validate(&serial),Ok(()));
    }

}
