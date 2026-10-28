//! Strict complete focused comparison evidence, separate from browser acceptance.
pub const BEGIN: &str = "AluminOS: MEMORY-COMPARE BEGIN v=1 guard-pages=true warmup=3 measured=11";
pub const CORRECTNESS: &str = "AluminOS: MEMORY-COMPARE CORRECTNESS PASS lengths=264 alignments=256 guard-pairs=4 unsigned-signs=2 alias=true";
pub fn validate(serial: &str) -> Result<(), String> {
    if !serial.ends_with('\n') || serial.contains("FAIL") || serial.contains("BROWSER entry-result")
        || serial.contains("MAPPING-BENCHMARK BEGIN") || serial.contains("MEMORY-FILL BEGIN") || serial.contains("MEMORY-PRIMITIVES BEGIN") {
        return Err("comparison failed, truncated, or ran unrelated suites".into());
    }
    let lines:Vec<_>=serial.lines().collect();
    let unique=|marker:&str| -> Result<usize,String> {
        let positions:Vec<_>=lines.iter().enumerate().filter(|(_,l)|**l==marker).map(|(i,_)|i).collect();
        if positions.len()!=1 {return Err(format!("missing/duplicate {marker}"));} Ok(positions[0])
    };
    let begin=unique(BEGIN)?; let correctness=unique(CORRECTNESS)?;
    let end=unique("AluminOS: MEMORY-COMPARE PASS")?; let pass=unique("AluminOS: TEST PASS")?;
    if !(begin<correctness && correctness<end && end<pass) {return Err("comparison evidence order".into());}
    let records:Vec<_>=lines.iter().filter(|l|l.starts_with('{')).collect();
    if records.len()!=6*3*4*2*14 {return Err("incomplete comparison matrix".into());}
    let mut records=records.into_iter();
    for bytes in [8,32,128,256,4096,65536] {for (ao,bo) in [(0,0),(1,0),(1,3)] {
        for case in ["equal","first","middle","last"] {for name in ["memcmp","candidate"] {for trial in -3..11 {
            let raw=records.next().unwrap();
            if !lines[correctness+1..end].contains(raw) {return Err("comparison trial outside markers".into());}
            let row:serde_json::Value=serde_json::from_str(raw).map_err(|e|e.to_string())?;
            if row.as_object().is_none_or(|o|o.len()!=9) || row["benchmark"]!="native-memory-compare-v1"
                || row["bytes"]!=bytes || row["left_offset"]!=ao || row["right_offset"]!=bo || row["case"]!=case
                || row["implementation"]!=name || row["trial"]!=trial || row["iterations"]!=(1048576/bytes).min(4096)
                || row["ns"].as_u64().is_none() {return Err("invalid/reordered comparison trial".into());}
        }}}
    }}
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn transcript() -> String {
        let mut s=format!("{BEGIN}\n{CORRECTNESS}\n");
        for bytes in [8,32,128,256,4096,65536] {for (ao,bo) in [(0,0),(1,0),(1,3)] {
            for case in ["equal","first","middle","last"] {for implementation in ["memcmp","candidate"] {for trial in -3..11 {
                let row=serde_json::json!({"benchmark":"native-memory-compare-v1","bytes":bytes,"left_offset":ao,"right_offset":bo,"case":case,"implementation":implementation,"trial":trial,"iterations":(1048576/bytes).min(4096),"ns":1});
                s.push_str(&format!("{row}\n"));
            }}}
        }}
        s.push_str("AluminOS: MEMORY-COMPARE PASS\nAluminOS: TEST PASS\n"); s
    }
    #[test]
    fn exact_matrix_and_corruption() {
        let s=transcript();
        assert_eq!(validate(&s),Ok(()));
        assert_eq!(validate(&s.replace('\n',"\r\n")),Ok(()));
        for (from,to) in [("\"bytes\":8,","\"bytes\":9,"),("\"left_offset\":1","\"left_offset\":2"),
            ("\"right_offset\":3","\"right_offset\":2"),("\"case\":\"middle\"","\"case\":\"first\""),
            ("\"implementation\":\"candidate\"","\"implementation\":\"memcmp\""),
            ("\"trial\":-3","\"trial\":-2"),("\"iterations\":4096","\"iterations\":4097"),
            ("\"ns\":1","\"ns\":-1"),(CORRECTNESS,""),("MEMORY-COMPARE PASS","MEMORY-COMPARE FAIL")] {
            assert!(validate(&s.replacen(from,to,1)).is_err(),"accepted {from}");
        }
        let row=s.lines().find(|l|l.starts_with('{')).unwrap();
        assert!(validate(&s.replacen(&format!("{row}\n"),"",1)).is_err());
        assert!(validate(&s.replacen(row,&format!("{row}\n{row}"),1)).is_err());
        assert!(validate(&s[..s.len()-1]).is_err());
        assert!(validate(&format!("{s}AluminOS: BROWSER entry-result=0\n")).is_err());
    }
}
