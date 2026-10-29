//! Exact bounded guest protocol; does not accept browser/performance claims.
pub fn validate(serial:&str)->Result<(),String> {
    if !serial.ends_with('\n') || serial.contains("FAIL") || serial.contains("MAPPING-BENCHMARK BEGIN") || serial.contains("BROWSER entry-result") {
        return Err("owner ledger failed, truncated or ran an unrelated workload".into());
    }
    let markers=["AluminOS: OWNER-LEDGER BEGIN v=1 live=64 vm=32",
        "AluminOS: OWNER-LEDGER ANON PASS zero=true pinned=true reuse=63 exact=true",
        "AluminOS: OWNER-LEDGER VM PASS mismatch-unpins=true protect=true exact=true",
        "AluminOS: OWNER-LEDGER RESERVATION PASS exports=true holes=rejected zero=true preserved=true pins=retired exact=true",
        "AluminOS: OWNER-LEDGER PASS","AluminOS: TEST PASS"];
    let observed:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: OWNER-LEDGER") || *l=="AluminOS: TEST PASS").collect();
    if observed!=markers {return Err("incomplete, duplicate or reordered owner ledger evidence".into());}
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_ledger_protocol_rejects_partial_duplicate_and_unrelated_runs() {
        let lines=["AluminOS: OWNER-LEDGER BEGIN v=1 live=64 vm=32",
            "AluminOS: OWNER-LEDGER ANON PASS zero=true pinned=true reuse=63 exact=true",
            "AluminOS: OWNER-LEDGER VM PASS mismatch-unpins=true protect=true exact=true",
        "AluminOS: OWNER-LEDGER RESERVATION PASS exports=true holes=rejected zero=true preserved=true pins=retired exact=true",
            "AluminOS: OWNER-LEDGER PASS","AluminOS: TEST PASS"];
        let valid=lines.join("\n")+"\n";assert!(validate(&valid).is_ok());
        for i in 0..lines.len() {
            assert!(validate(&(lines.iter().enumerate().filter(|(j,_)|*j!=i).map(|(_,s)|*s).collect::<Vec<_>>().join("\n")+"\n")).is_err());
            assert!(validate(&(valid.clone()+lines[i]+"\n")).is_err());
        }
        assert!(validate(valid.trim_end()).is_err());
        assert!(validate(&(valid+"AluminOS: MAPPING-BENCHMARK BEGIN\n")).is_err());
    }
}
