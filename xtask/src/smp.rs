//! Stage-one evidence requires actual delivery on every admitted CPU.
pub fn validate(serial: &str) -> Result<(), String> {
    validate_topology(serial,4)
}
pub fn validate_topology(serial: &str, cpus: usize) -> Result<(), String> {
    if !(1..=64).contains(&cpus) {return Err("unsupported CPU count".into());}
    let mut expected = vec![format!("AluminOS: SMP BEGIN cpus={cpus}")];
    for cpu in 0..cpus {
        expected.push(format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true"));
    }
    expected.push(format!("AluminOS: SMP PASS cpus={cpus}"));
    let observed: Vec<_> = serial.lines().filter(|line| line.starts_with("AluminOS: SMP ")).collect();
    if !serial.ends_with('\n') || serial.contains("FAIL") || observed != expected {
        return Err("missing, failed, duplicate or reordered per-CPU SMP evidence".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn topology_evidence_must_match_requested_cpu_count() {
        for cpus in [1, 2, 3, 4, 8, 64] {
            let mut serial = format!("AluminOS: SMP BEGIN cpus={cpus}\n");
            for cpu in 0..cpus {
                serial += &format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");
            }
            serial += &format!("AluminOS: SMP PASS cpus={cpus}\n");
            assert!(validate_topology(&serial, cpus).is_ok());
            assert!(validate_topology(&serial, if cpus == 1 {2} else {cpus - 1}).is_err());
            assert!(validate_topology(&serial.replace("sgi=true", "sgi=false"), cpus).is_err());
        }
        for invalid in [0, 65] { assert!(validate_topology("", invalid).is_err()); }
    }
    #[test]
    fn rejects_boot_only_missing_cpu_and_duplicate_delivery() {
        assert!(validate("AluminOS: TEST PASS\n").is_err());
        let mut lines = vec!["AluminOS: SMP BEGIN cpus=4".to_owned()];
        for cpu in 0..4 { lines.push(format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true")); }
        lines.push("AluminOS: SMP PASS cpus=4".into());
        let valid = lines.join("\n") + "\n";
        assert!(validate(&valid).is_ok());
        for i in 0..lines.len() {
            let mut missing=lines.clone();missing.remove(i);
            assert!(validate(&(missing.join("\n")+"\n")).is_err());
            let mut duplicate=lines.clone();duplicate.insert(i,lines[i].clone());
            assert!(validate(&(duplicate.join("\n")+"\n")).is_err());
        }
        assert!(validate(&valid.replace("timer=true", "timer=false")).is_err());
        assert!(validate(&valid.replace("sgi=true", "sgi=false")).is_err());
    }
}

/// Every CPU must observe each of four retired views in each round. This
/// protocol is supplemental to normal lifecycle and stage-one IRQ validation.
pub fn validate_memory(serial: &str) -> Result<(), String> {
    validate(serial)?;
    let expected = memory_markers();
    let observed: Vec<_> = serial.lines().filter(|line| line.starts_with("AluminOS: SMP-MEMORY ")).collect();
    if observed != expected { return Err("missing or inconsistent four-CPU owned-memory/fault evidence".into()); }
    for marker in service_markers() {
        if serial.lines().filter(|line| *line == marker).count() != 1 {
            return Err(format!("missing or duplicate shared-service evidence: {marker}"));
        }
    }
    Ok(())
}
fn memory_markers() -> Vec<String> {
    let mut markers=vec!["AluminOS: SMP-MEMORY BEGIN cpus=4 rounds=256".into()];
    for id in 0..4 {
        markers.push(format!("AluminOS: SMP-MEMORY CPU id={id} heap=256 allocations=256 maps=256 protects=512 unmaps=256 unmap-faults=1024"));
    }
    markers.push("AluminOS: SMP-MEMORY PASS owners=0 backing=restored".into());
    markers
}
fn service_markers() -> [&'static str; 11] {
    [
        "AluminOS: SMP-PERSONALITY PASS cpus=4 anonymous=1024 maps=1024 protects=2048 unmaps=1024 pins=retired state=serialized backing=restored",
        "AluminOS: SMP-PREPARATION PASS allocator=cpu1 peer-wake=cpu0 pending=true extra-owners=2 retired=true",
        "AluminOS: SMP-RESERVATION PASS cpus=4 reserved-per-cpu=268435456 committed-per-cpu=69632 holes=fault overlap=rejected backing-failure=retry peer-retirement=true",
        "AluminOS: SMP-RESERVATION-RUNTIME PASS cpus=4 holes=rejected commit-failure=retry preparation-wake=true preparing-release=busy pinned-release=busy backing=restored",
        "AluminOS: SMP-PERSONALITY-ADMISSION PASS cpus=4 rounds=256 peer=independent reentry=rejected invalid=rejected restored=true",
        "AluminOS: SMP-WAIT-IDENTITY PASS cpus=4 acquisitions=2048 shared=true stale-distinct=true live=0",
        "AluminOS: SMP-TCBS PASS cpus=4 registrations=1024 peer-lookup=true duplicate=rejected full=rejected peer-remove=true live=0",
        "AluminOS: SMP-EXECUTOR PASS cpus=4 captures=1024 run=owner destroy=owner notify=1024 live=0",
        "AluminOS: SMP-FILES PASS cpus=4 appends=1024 bytes=8192 records=unique intact=true owners=retired",
        "AluminOS: SMP-SURFACES PASS cpus=4 rounds=256 retained-readers=blocked wrong-writer=blocked pixels=reused release-readers=retained",
        "AluminOS: SMP-MASKS PASS cpus=4 rounds=256 foreign=rejected stale=rejected lifo=checked daif=restored",
    ]
}
#[cfg(test)]
mod memory_tests {
    use super::*;
    #[test]
    fn requires_every_cpu_and_every_retirement_fault() {
        let mut boot="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for id in 0..4 { boot+=&format!("AluminOS: SMP CPU id={id} online=true timer=true sgi=true\n"); }
        boot+="AluminOS: SMP PASS cpus=4\n";
        assert!(validate_memory(&(boot.clone()+"AluminOS: TEST PASS\n")).is_err());
        let mut markers=memory_markers();
        markers.extend(service_markers().map(str::to_owned));
        let valid=boot.clone()+&markers.join("\n")+"\nAluminOS: TEST PASS\n";
        assert!(validate_memory(&valid).is_ok());
        for index in 0..markers.len() {
            let mut missing=markers.clone();missing.remove(index);
            assert!(validate_memory(&(boot.clone()+&missing.join("\n")+"\n")).is_err());
            let mut duplicate=markers.clone();duplicate.insert(index,markers[index].clone());
            assert!(validate_memory(&(boot.clone()+&duplicate.join("\n")+"\n")).is_err());
        }
        for (from,to) in [("unmap-faults=1024","unmap-faults=1023"),("backing=restored","backing=leaked"),("owners=0","owners=1")] {
            assert!(validate_memory(&valid.replace(from,to)).is_err());
        }
    }
}

/// Stage3 requires real scheduler execution, remote wake/idle and a million
/// completed wake iterations. Bring-up alone is an intentional red observation.
pub fn validate_scheduler(serial: &str) -> Result<(), String> {
    validate(serial)?;
    let required = [
        "AluminOS: SMP-TRANSFER PASS tasks=4 remote=3 creator=cpu0 owners=send home=fixed",
        "AluminOS: SMP-SCHEDULER PASS cpus=4 affinity=fixed tls=isolated joins=complete",
        "AluminOS: SMP-WAKE PASS iterations=1000000 lost=0 idle=sgi deadline=timer",
    ];
    for marker in required {
        if serial.lines().filter(|line| *line == marker).count() != 1 {
            return Err(format!("missing or duplicate stage3 evidence: {marker}"));
        }
    }
    let numbers = |line: &str, prefix: &str, keys: &[&str]| -> Result<Vec<u64>, String> {
        let fields: Vec<_> = line.strip_prefix(prefix).ok_or("wrong evidence prefix")?.split_whitespace().collect();
        if fields.len() != keys.len() { return Err("wrong evidence field count".into()); }
        fields.iter().zip(keys).map(|(field, key)| {
            field.strip_prefix(&format!("{key}=")).ok_or_else(|| "wrong evidence field".to_owned())?
                .parse().map_err(|_| "invalid evidence number".to_owned())
        }).collect()
    };
    let cpu_lines: Vec<_> = serial.lines().filter(|l| l.starts_with("AluminOS: SMP-SCHEDULER CPU ")).collect();
    if cpu_lines.len() != 4 { return Err("missing or duplicate scheduler CPU evidence".into()); }
    let mut idle_sgi = 0u64;
    for (cpu, line) in cpu_lines.iter().enumerate() {
        let v = numbers(line, "AluminOS: SMP-SCHEDULER CPU ", &["id", "receipts", "timer", "wfi", "wfi-sgi", "notifications", "timer-irqs", "sgi-irqs"])?;
        if v[0] != cpu as u64 || v[1] != 250_000 || v[2] != 1 || v[3] == 0 || v[4] > v[3]
            || v[5] == 0 || v[6] == 0 || v[7] == 0 || v[4] > v[7] {
            return Err("inconsistent scheduler CPU evidence".into());
        }
        idle_sgi = idle_sgi.checked_add(v[4]).ok_or("idle count overflow")?;
    }
    if idle_sgi == 0 { return Err("no SGI idle wake evidence".into()); }
    let latencies: Vec<_> = serial.lines().filter(|l| l.starts_with("AluminOS: SMP-WAKE LATENCY ")).collect();
    if latencies.len() != 1 { return Err("missing or duplicate wake latency".into()); }
    let v = numbers(latencies[0], "AluminOS: SMP-WAKE LATENCY ", &["count", "min-ns", "max-ns", "sum-ns"])?;
    if v[0] != 1_000_000 || v[1] > v[2] || (v[3] as u128) < v[0] as u128 * v[1] as u128
        || (v[3] as u128) > v[0] as u128 * v[2] as u128 {
        return Err("inconsistent wake latency".into());
    }
    let mut bins = [false; 32];
    let mut samples = 0u64;
    for line in serial.lines().filter(|l| l.starts_with("AluminOS: SMP-WAKE HIST ")) {
        let h = numbers(line, "AluminOS: SMP-WAKE HIST ", &["log2-ns", "count"])?;
        if h[0] >= 32 || bins[h[0] as usize] || h[1] == 0 { return Err("invalid or duplicate latency bin".into()); }
        bins[h[0] as usize] = true;
        samples = samples.checked_add(h[1]).ok_or("histogram overflow")?;
    }
    if samples != v[0] { return Err("incomplete latency histogram".into()); }

    Ok(())
}

#[cfg(test)]
mod scheduler_tests {
    use super::*;
    #[test]
    fn bringup_is_not_scheduler_acceptance() {
        let mut serial = "AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for id in 0..4 { serial += &format!("AluminOS: SMP CPU id={id} online=true timer=true sgi=true\n"); }
        serial += "AluminOS: SMP PASS cpus=4\n";
        assert!(validate(&serial).is_ok());
        assert!(validate_scheduler(&serial).is_err());
        serial += "AluminOS: SMP-SCHEDULER PASS cpus=4 affinity=fixed tls=isolated joins=complete\n";
        assert!(validate_scheduler(&serial).is_err());
        serial += "AluminOS: SMP-WAKE PASS iterations=1000000 lost=0 idle=sgi deadline=timer\n";
        assert!(validate_scheduler(&serial).is_err());
        serial += "AluminOS: SMP-TRANSFER PASS tasks=4 remote=3 creator=cpu0 owners=send home=fixed\n";
        assert!(validate_scheduler(&serial).is_err());
        for cpu in 0..4 { serial += &format!("AluminOS: SMP-SCHEDULER CPU id={cpu} receipts=250000 timer=1 wfi=10 wfi-sgi=9 notifications=10 timer-irqs=1 sgi-irqs=10\n"); }
        serial += "AluminOS: SMP-WAKE LATENCY count=1000000 min-ns=1024 max-ns=1024 sum-ns=1024000000\nAluminOS: SMP-WAKE HIST log2-ns=10 count=1000000\n";
        assert!(validate_scheduler(&serial).is_ok());
        for (from, to) in [("1000000", "999999"), ("receipts=250000", "receipts=249999"),
            ("timer-irqs=1", "timer-irqs=0"), ("wfi-sgi=9", "wfi-sgi=0"),
            ("sum-ns=1024000000", "sum-ns=1"), ("log2-ns=10", "log2-ns=32")] {
            assert!(validate_scheduler(&serial.replace(from, to)).is_err());
        }
        for line in serial.lines().filter(|l| l.contains("SMP-SCHEDULER CPU") || l.contains("SMP-WAKE LATENCY") || l.contains("SMP-WAKE HIST")) {
            assert!(validate_scheduler(&serial.replace(&format!("{line}\n"), "")).is_err());
            assert!(validate_scheduler(&(serial.clone() + line + "\n")).is_err());
        }
    }
}

/// Stage4 starts red: scheduler execution alone does not establish native
/// foreign entry, owner-only executor dispatch or secondary panic completion.
pub fn validate_personality(serial: &str) -> Result<(), String> {
    validate(serial)?;
    for marker in [
        "AluminOS: SMP-PTHREAD PASS affinity=fixed tls=isolated joins=complete",
        "AluminOS: SMP-OWNER PASS consumer=single ordering=preserved wake=ipi",
        "AluminOS: SMP-WORKER-PANIC PASS secondary=terminated peers=progress",
    ] {
        if serial.lines().filter(|line| *line == marker).count() != 1 {
            return Err(format!("missing or duplicate stage4 evidence: {marker}"));
        }
    }
    Ok(())
}
#[cfg(test)]
mod personality_tests {
    use super::*;
    #[test]
    fn bringup_does_not_prove_foreign_execution_or_failure_isolation() {
        let mut serial = "AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for id in 0..4 { serial += &format!("AluminOS: SMP CPU id={id} online=true timer=true sgi=true\n"); }
        serial += "AluminOS: SMP PASS cpus=4\n";
        assert!(validate(&serial).is_ok());
        assert!(validate_personality(&serial).is_err());
        serial += "AluminOS: SMP-PTHREAD PASS affinity=fixed tls=isolated joins=complete\n";
        assert!(validate_personality(&serial).is_err());
        serial += "AluminOS: SMP-OWNER PASS consumer=single ordering=preserved wake=ipi\n";
        assert!(validate_personality(&serial).is_err());
        serial += "AluminOS: SMP-WORKER-PANIC PASS secondary=terminated peers=progress\n";
        assert!(validate_personality(&serial).is_ok());
        assert!(validate_personality(&serial.replace("secondary=terminated", "secondary=wedged")).is_err());
    }
}

/// Production Host must survive secondary admission, retain CPU0 device runtime,
/// and serve shared native operations on all admitted CPUs.
pub fn validate_host(serial:&str)->Result<(),String>{
    validate(serial)?;
    for marker in [
        "AluminOS: SMP-REQUESTS PASS accepted=4 terminals=4 data=1 body-identity=retained capacity=input+output panic-drops=2 cancel=peer completion=peer stale=rejected retirement=worker+delivery",
        "AluminOS: SMP-OPERATION PASS home=2 caught=1 drops=1 success=2 unwind-peers=0,1,3 terminal=42 joined=4",
        "AluminOS: SMP-HOST PASS cpus=4 shared=real primary-runtime=retained",
        "AluminOS: SMP-HOST-IRQ PASS primary-sgi=delivered secondary-timers=delivered",
        "AluminOS: SMP-HOST RD-LEASE PASS home=2 bytes=65536 duplicate=rejected stopped=rejected",
        "AluminOS: SMP-HOST-SCHEDULER PASS cpus=4 receipts=1024 home=authenticated tls=restored joined=4",
    ]{
        if serial.lines().filter(|l|*l==marker).count()!=1{return Err(format!("missing or duplicate Host SMP evidence: {marker}"));}
    }
    let cpus:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: SMP-HOST CPU ")).collect();
    if cpus.len()!=4{return Err("missing or duplicate native Host CPU records".into());}
    for (cpu,line) in cpus.iter().enumerate(){
        let prefix=format!("AluminOS: SMP-HOST CPU id={cpu} rounds=64 maps=64 protects=128 unmaps=64 ns=");
        let elapsed=line.strip_prefix(&prefix).and_then(|n|n.parse::<u64>().ok());
        if elapsed.is_none_or(|n|n==0){return Err("invalid native Host per-CPU evidence".into());}
    }

    Ok(())
}

#[cfg(test)]
mod host_tests{
    use super::*;
    #[test]
    fn host_requires_real_primary_and_each_secondary_service_record(){
        let mut s="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for id in 0..4{s+=&format!("AluminOS: SMP CPU id={id} online=true timer=true sgi=true\n");}
        s+="AluminOS: SMP PASS cpus=4\n";
        assert!(validate_host(&s).is_err());
        s+="AluminOS: SMP-HOST PASS cpus=4 shared=real primary-runtime=retained\nAluminOS: SMP-HOST-IRQ PASS primary-sgi=delivered secondary-timers=delivered\n";
        assert!(validate_host(&s).is_err());
        for id in 0..4{s+=&format!("AluminOS: SMP-HOST CPU id={id} rounds=64 maps=64 protects=128 unmaps=64 ns=1000\n");}
        assert!(validate_host(&s).is_err());
        s+="AluminOS: SMP-REQUESTS PASS accepted=4 terminals=4 data=1 body-identity=retained capacity=input+output panic-drops=2 cancel=peer completion=peer stale=rejected retirement=worker+delivery\n";
        s+="AluminOS: SMP-OPERATION PASS home=2 caught=1 drops=1 success=2 unwind-peers=0,1,3 terminal=42 joined=4\n";
        s+="AluminOS: SMP-HOST-SCHEDULER PASS cpus=4 receipts=1024 home=authenticated tls=restored joined=4\n";
        s+="AluminOS: SMP-HOST RD-LEASE PASS home=2 bytes=65536 duplicate=rejected stopped=rejected\n";
        assert!(validate_host(&s).is_ok());
        assert!(validate_host(&s.replace("ns=1000","ns=0")).is_err());
        assert!(validate_host(&s.replace("maps=64","maps=63")).is_err());
        for line in s.lines().filter(|l|l.starts_with("AluminOS: SMP-HOST")){
            assert!(validate_host(&s.replace(&format!("{line}\n"),"")).is_err());
            assert!(validate_host(&(s.clone()+line+"\n")).is_err());
        }
    }
}

/// Focused immutable-archive image, never a full browser acceptance run.
pub fn validate_foreign(serial:&str)->Result<(),String>{
    validate(serial)?;
    for marker in [
        "AluminOS: SMP-HTTP PASS worker=3 owner=0 manager=real output=bounded delayed-delivery=held",
        "AluminOS: SMP-HTTP-CANCEL PASS live=1 pending=true header-held=true terminal=owner manager-retired=true",
        "AluminOS: SMP-HTTP-PANIC PASS live=1 pending=true destroyed-before-terminal=true peers=0,1,2 exit=42",
        "AluminOS: SMP-SOURCE PASS producer=3 owner=1 race=poll-notify preserved=true retired=1",
        "AluminOS: SMP-RESERVATION PASS ordinary=2 native=2 active=counted nesting=3 captures=8 destroyed=8 fifo=true retry=identical destructor=counted",
        "AluminOS: SMP-PTHREAD PASS affinity=fixed tls=isolated joins=complete",
        "AluminOS: SMP-FOREIGN PASS owner=1 workers=2,3 archives=unchanged",
        "AluminOS: SMP-FOREIGN CONSTRUCTION leases=4 peer-reap=skipped",
        "AluminOS: SMP-EXECUTOR PASS owner=1 tasks=64 retired=64 ordering=fifo parked=true wake=sgi",
        "AluminOS: SMP-WORKER-PANIC PASS home=2 caught=1 drops=1 peer=3-progress terminal=returned-to-pthread",
    ]{
        if serial.lines().filter(|l|*l==marker).count()!=1{return Err(format!("missing or duplicate foreign SMP evidence: {marker}"));}
    }
    let primary: Vec<_> = serial.lines().filter_map(|l|
        l.strip_prefix("AluminOS: SMP-NETWORK-PRIMARY PASS input-batches=")).collect();
    if primary.len() != 1 { return Err("missing or duplicate primary input/display evidence".into()); }
    let (batches, presents) = primary[0].strip_suffix(" interval=https-pending")
        .and_then(|s| s.split_once(" presents=")).ok_or("invalid primary progress record")?;
    if [batches, presents].iter().any(|n| n.parse::<u64>().ok().is_none_or(|n| n == 0)) {
        return Err("no primary input/display progress during HTTPS".into());
    }
    let network_prefix = "AluminOS: SMP-NETWORK PASS home=3 revoked=cpu0 wrong-home=0,1 https=verified quarantine=sticky dma=retained primary-dispatch=";
    let network: Vec<_> = serial.lines().filter_map(|l| l.strip_prefix(network_prefix)).collect();
    if network.len() != 1 || network[0].parse::<u64>().ok().is_none_or(|n| n == 0) {
        return Err("missing or invalid fixed-home network evidence".into());
    }
    let idle:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: SMP-EXECUTOR IDLE ")).collect();
    if idle.len()!=1{return Err("missing or duplicate executor idle evidence".into());}
    let (wfi,sgi)=idle[0].strip_prefix("AluminOS: SMP-EXECUTOR IDLE wfi=").and_then(|s|s.split_once(" sgi=")).ok_or("invalid executor idle evidence")?;
    let wfi=wfi.parse::<u64>().map_err(|_|"invalid executor WFI count")?;
    let sgi=sgi.parse::<u64>().map_err(|_|"invalid executor SGI count")?;
    if wfi<64 || sgi==0 || sgi>wfi{return Err("executor did not wake from real SGI idle".into());}
    let workers:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: SMP-FOREIGN WORKER ")).collect();
    if workers.len()!=4{return Err("missing or duplicate pthread worker records".into());}
    let mut addresses=Vec::new();let mut identities=Vec::new();
    for (id,line) in workers.iter().enumerate(){
        let prefix=format!("AluminOS: SMP-FOREIGN WORKER id={id} home={} tls=",2+id%2);
        let parts=line.strip_prefix(&prefix).and_then(|s|s.strip_suffix(" rounds=128")).and_then(|s|s.split_once(" identity="));
        let (tls,identity)=parts.ok_or("invalid pthread placement/rounds")?;
        let tls=tls.parse::<u64>().map_err(|_|"invalid pthread TLS")?;
        let identity=identity.parse::<u64>().map_err(|_|"invalid pthread identity")?;
        if tls==0 || identity==0 || addresses.contains(&tls) || identities.contains(&identity){return Err("nonexclusive pthread identity/TLS".into());}
        addresses.push(tls);identities.push(identity);
    }
    Ok(())
}

#[cfg(test)]
mod foreign_tests{
    use super::*;
    #[test]
    fn foreign_gate_requires_each_actual_worker_home_and_distinct_tls(){
        let mut serial="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for cpu in 0..4{serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");}
        serial+="AluminOS: SMP PASS cpus=4\nAluminOS: SMP-PTHREAD PASS affinity=fixed tls=isolated joins=complete\nAluminOS: SMP-FOREIGN PASS owner=1 workers=2,3 archives=unchanged\nAluminOS: SMP-FOREIGN CONSTRUCTION leases=4 peer-reap=skipped\nAluminOS: SMP-EXECUTOR PASS owner=1 tasks=64 retired=64 ordering=fifo parked=true wake=sgi\nAluminOS: SMP-EXECUTOR IDLE wfi=64 sgi=64\n";
        assert!(validate_foreign(&serial).is_err());
        for id in 0..4{serial+=&format!("AluminOS: SMP-FOREIGN WORKER id={id} home={} tls={} identity={} rounds=128\n",2+id%2,100+id,200+id);}
        serial+="AluminOS: SMP-WORKER-PANIC PASS home=2 caught=1 drops=1 peer=3-progress terminal=returned-to-pthread\n";
        assert!(validate_foreign(&serial).is_err());
        serial += "AluminOS: SMP-NETWORK-PRIMARY PASS input-batches=17 presents=13 interval=https-pending\n";
        serial += "AluminOS: SMP-NETWORK PASS home=3 revoked=cpu0 wrong-home=0,1 https=verified quarantine=sticky dma=retained primary-dispatch=17\n";
        serial += "AluminOS: SMP-HTTP PASS worker=3 owner=0 manager=real output=bounded delayed-delivery=held\n";
        serial += "AluminOS: SMP-HTTP-CANCEL PASS live=1 pending=true header-held=true terminal=owner manager-retired=true\n";
        serial += "AluminOS: SMP-HTTP-PANIC PASS live=1 pending=true destroyed-before-terminal=true peers=0,1,2 exit=42\n";
        serial += "AluminOS: SMP-SOURCE PASS producer=3 owner=1 race=poll-notify preserved=true retired=1\n";
        serial += "AluminOS: SMP-RESERVATION PASS ordinary=2 native=2 active=counted nesting=3 captures=8 destroyed=8 fifo=true retry=identical destructor=counted\n";
        assert!(validate_foreign(&serial).is_ok());
        for (old,new) in [("home=2","home=1"),("tls=101","tls=100"),("identity=201","identity=200"),("rounds=128","rounds=127"),("wfi=64","wfi=63"),("sgi=64","sgi=0"),("sgi=64","sgi=65"),("primary-dispatch=17","primary-dispatch=0"),("input-batches=17","input-batches=0"),("presents=13","presents=0")]{assert!(validate_foreign(&serial.replace(old,new)).is_err());}
        for line in serial.lines().filter(|l|l.contains("WORKER") || l.contains("SMP-HTTP") || l.contains("SMP-SOURCE") || l.contains("SMP-RESERVATION")){
            assert!(validate_foreign(&serial.replace(&format!("{line}\n"),"")).is_err());
            assert!(validate_foreign(&(serial.clone()+line+"\n")).is_err());
        }
    }
}

/// Real BrowserOwner construction is required in addition to SMP admission.
pub fn validate_browser_owner(serial:&str)->Result<(),String>{
    validate_browser_owner_mode(serial, false)
}
fn validate_browser_owner_mode(serial: &str, stress: bool) -> Result<(), String> {
    crate::owner_ledger::validate(serial)?;
    validate(serial)?;
    let marker="AluminOS: SMP-BROWSER-OWNER PASS owner=0 workers=1,2,3 executor=owner devices=retained";
    if serial.lines().filter(|line|*line==marker).count()!=1{return Err("missing or duplicate real SMP BrowserOwner evidence".into());}
    for required in [
        "AluminOS: SMP-HTTP-TERMINAL PASS published-before-notify=true",
        if stress { "AluminOS: SMP-HTTP-STRESS PASS requests=10000 complete=8971 cancelled=997 shutdown=32 terminals=10000 owner=0" } else { "AluminOS: SMP-HTTP-OWNER-PANIC PASS worker=2 owner=0 unwind=true destroyed=true peers=0,1,3 terminal=8 rejected=true" },
        "AluminOS: SMP-HTTP-OWNER PASS worker=2 owner=0 headers=1 bytes=54 finish=1 nested=true",
        "AluminOS: SMP-HTTP-SHUTDOWN PASS requests=0 callbacks=0 captures=retired source=retired worker=finished",
        if stress { "AluminOS: SMP-HTTP-WORKER joined cpu=2 exit=0" } else { "AluminOS: SMP-HTTP-WORKER joined cpu=2 exit=42" },
    ] {
        if serial.lines().filter(|line| *line == required).count() != 1 {
            return Err("missing or duplicate native HTTP teardown evidence".into());
        }
    }
    let console="AluminOS: SMP-BROWSER-CONSOLE PASS stdout=peer diagnostic=held progress=true";
    if serial.lines().filter(|line|*line==console).count()!=1{return Err("missing concurrent console progress evidence".into());}
    let sync="AluminOS: SMP-BROWSER-SYNC mutex=true condvar=true rounds=1024";
    if serial.lines().filter(|line|*line==sync).count()!=1{return Err("missing actual pthread mutex/condition evidence".into());}
    validate_browser_threads(serial, &[1,2,3,1], 64)?;
    let idle:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: SMP-BROWSER-IDLE ")).collect();
    if idle.len()!=1{return Err("missing primary browser WFI/SGI evidence".into());}
    let (wfi,sgi)=idle[0].strip_prefix("AluminOS: SMP-BROWSER-IDLE wfi=").and_then(|s|s.split_once(" sgi=")).ok_or("invalid primary idle counts")?;
    let wfi=wfi.parse::<u64>().map_err(|_|"invalid primary WFI")?;let sgi=sgi.parse::<u64>().map_err(|_|"invalid primary SGI")?;
    if wfi<64 || sgi==0 || sgi>wfi{return Err("incomplete primary WFI/SGI wake".into());}
    Ok(())
}

fn validate_browser_threads(serial: &str, homes: &[usize;4], remote_notify: u64) -> Result<(),String>{
    let workers:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: SMP-BROWSER-WORKER ")).collect();
    if workers.len()!=4{return Err("missing or duplicate actual browser workers".into());}
    let mut tls_seen=Vec::new();let mut ids=Vec::new();
    for (id,line) in workers.iter().enumerate(){
        let prefix=format!("AluminOS: SMP-BROWSER-WORKER id={id} home={} tls=",homes[id]);
        let (tls,identity)=line.strip_prefix(&prefix).and_then(|s|s.strip_suffix(" rounds=128")).and_then(|s|s.split_once(" identity=")).ok_or("invalid browser worker placement")?;
        let tls=tls.parse::<u64>().map_err(|_|"invalid browser TLS")?;
        let identity=identity.parse::<u64>().map_err(|_|"invalid browser identity")?;
        if tls==0 || identity==0 || tls_seen.contains(&tls) || ids.contains(&identity){return Err("nonexclusive browser worker TLS/identity".into());}
        tls_seen.push(tls);ids.push(identity);
    }
    let executor:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: SMP-BROWSER-EXECUTOR ")).collect();
    if executor.len()!=1{return Err("missing or duplicate real browser executor".into());}
    let waits=executor[0].strip_prefix(&format!("AluminOS: SMP-BROWSER-EXECUTOR owner=0 tasks=64 retired=64 remote-notify={remote_notify} waits=")).and_then(|s|s.parse::<u64>().ok()).ok_or("invalid browser executor counts")?;
    if waits<64{return Err("browser owner did not wait for every producer".into());}
    Ok(())
}

#[cfg(test)]
mod browser_owner_tests {
    use super::validate_browser_owner;
    #[test]
    fn boot_and_ledger_do_not_substitute_for_actual_owner_execution(){
        let mut serial=String::from("AluminOS: SMP BEGIN cpus=4\n");
        for cpu in 0..4{serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");}
        serial+="AluminOS: SMP PASS cpus=4\nAluminOS: OWNER-LEDGER BEGIN v=1 live=64 vm=32\nAluminOS: OWNER-LEDGER ANON PASS zero=true pinned=true reuse=63 exact=true\nAluminOS: OWNER-LEDGER VM PASS mismatch-unpins=true protect=true exact=true\nAluminOS: OWNER-LEDGER RESERVATION PASS exports=true holes=rejected zero=true preserved=true pins=retired exact=true\nAluminOS: OWNER-LEDGER PASS\nAluminOS: TEST PASS\n";
        assert!(validate_browser_owner(&serial).is_err());
        serial+="AluminOS: SMP-HTTP-TERMINAL PASS published-before-notify=true\nAluminOS: SMP-HTTP-OWNER-PANIC PASS worker=2 owner=0 unwind=true destroyed=true peers=0,1,3 terminal=8 rejected=true\nAluminOS: SMP-HTTP-OWNER PASS worker=2 owner=0 headers=1 bytes=54 finish=1 nested=true\nAluminOS: SMP-HTTP-SHUTDOWN PASS requests=0 callbacks=0 captures=retired source=retired worker=finished\nAluminOS: SMP-HTTP-WORKER joined cpu=2 exit=42\nAluminOS: SMP-BROWSER-OWNER PASS owner=0 workers=1,2,3 executor=owner devices=retained\nAluminOS: SMP-BROWSER-EXECUTOR owner=0 tasks=64 retired=64 remote-notify=64 waits=64\nAluminOS: SMP-BROWSER-IDLE wfi=64 sgi=64\nAluminOS: SMP-BROWSER-SYNC mutex=true condvar=true rounds=1024\nAluminOS: SMP-BROWSER-CONSOLE PASS stdout=peer diagnostic=held progress=true\n";
        for id in 0..4{serial+=&format!("AluminOS: SMP-BROWSER-WORKER id={id} home={} tls={} identity={} rounds=128\n",1+id%3,100+id,200+id);}
        assert!(validate_browser_owner(&serial).is_ok());
        let stress_marker="AluminOS: SMP-HTTP-STRESS PASS requests=10000 complete=8971 cancelled=997 shutdown=32 terminals=10000 owner=0";
        let stress=serial.replace("AluminOS: SMP-HTTP-OWNER-PANIC PASS worker=2 owner=0 unwind=true destroyed=true peers=0,1,3 terminal=8 rejected=true",stress_marker)
            .replace("SMP-HTTP-WORKER joined cpu=2 exit=42","SMP-HTTP-WORKER joined cpu=2 exit=0");
        assert!(super::validate_http_stress(&stress).is_ok());
        assert!(super::validate_http_stress(&serial).is_err());
        for (old,new) in [("terminals=10000","terminals=9999"),("cancelled=997","cancelled=0"),("shutdown=32","shutdown=0"),("exit=0","exit=42")] {
            assert!(super::validate_http_stress(&stress.replace(old,new)).is_err());
        }
        assert!(super::validate_http_stress(&(stress.clone()+stress_marker+"\n")).is_err());
        for (old,new) in [("home=3","home=0"),("tls=101","tls=100"),("identity=201","identity=200"),("waits=64","waits=63"),("remote-notify=64","remote-notify=63"),("retired=64","retired=63"),("wfi=64","wfi=63"),("sgi=64","sgi=0"),("sgi=64","sgi=65")]{assert!(validate_browser_owner(&serial.replace(old,new)).is_err());}
        for line in serial.lines().filter(|l|l.starts_with("AluminOS: SMP-BROWSER")){
            assert!(validate_browser_owner(&serial.replace(&format!("{line}\n"),"")).is_err());
            assert!(validate_browser_owner(&(serial.clone()+line+"\n")).is_err());
        }
    }
}

/// Application-independent runtime: two real Send tasks per discovered home.
pub fn validate_runtime(serial: &str, cpus: usize) -> Result<(), String> {
    validate_topology(serial, cpus)?;
    let mut expected = Vec::new();
    for cpu in 0..cpus {
        expected.push(format!("AluminOS: SMP-RUNTIME CPU id={cpu} tasks=2 rounds=256 joins=2 maps=256 protects=512 unmaps=256"));
    }
    expected.push(format!("AluminOS: SMP-RUNTIME PASS cpus={cpus} tasks={} transfers={} turns={} fixed=true waits=complete stacks=owned backing=restored", cpus*2, cpus*2, cpus*256));
    let actual: Vec<_> = serial.lines().filter(|s|s.starts_with("AluminOS: SMP-RUNTIME ")).collect();
    if actual != expected { return Err("missing or inconsistent topology runtime evidence".into()); }
    Ok(())
}

#[cfg(test)]
mod runtime_tests {
    use super::*;
    #[test]
    fn runtime_requires_each_home_and_complete_retirement() {
        for cpus in [1,2,3,4,8] {
            let mut serial=format!("AluminOS: SMP BEGIN cpus={cpus}\n");
            for cpu in 0..cpus {serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");}
            serial+=&format!("AluminOS: SMP PASS cpus={cpus}\n");
            assert!(validate_runtime(&serial,cpus).is_err());
            for cpu in 0..cpus {serial+=&format!("AluminOS: SMP-RUNTIME CPU id={cpu} tasks=2 rounds=256 joins=2 maps=256 protects=512 unmaps=256\n");}
            serial+=&format!("AluminOS: SMP-RUNTIME PASS cpus={cpus} tasks={} transfers={} turns={} fixed=true waits=complete stacks=owned backing=restored\n",cpus*2,cpus*2,cpus*256);
            assert!(validate_runtime(&serial,cpus).is_ok());
            assert!(validate_runtime_retirement(&serial,cpus).is_err());
            let mut retired=serial.clone();
            for cpu in 0..cpus {retired+=&format!("AluminOS: SMP-RETIRE CPU id={cpu} primed=32 unmap-faults=32\n");}
            retired+=&format!("AluminOS: SMP-RETIRE PASS cpus={cpus} rounds=32 backing=retained-until-all-acks reuse=after-all-faults\n");
            assert!(validate_runtime_retirement(&retired,cpus).is_ok());
            for (old,new) in [("primed=32","primed=31"),("unmap-faults=32","unmap-faults=31"),("reuse=after-all-faults","reuse=early")] {
                assert!(validate_runtime_retirement(&retired.replace(old,new),cpus).is_err());
            }
            for (old,new) in [("joins=2","joins=1"),("rounds=256","rounds=255"),("unmaps=256","unmaps=255"),("fixed=true","fixed=false"),("backing=restored","backing=leaked")] {
                assert!(validate_runtime(&serial.replace(old,new),cpus).is_err());
            }
        }
    }
}

/// TLB retirement qualification is separate from successful mapping calls.
pub fn validate_runtime_retirement(serial: &str, cpus: usize) -> Result<(), String> {
    validate_runtime(serial,cpus)?;
    let mut expected=Vec::new();
    for cpu in 0..cpus {expected.push(format!("AluminOS: SMP-RETIRE CPU id={cpu} primed=32 unmap-faults=32"));}
    expected.push(format!("AluminOS: SMP-RETIRE PASS cpus={cpus} rounds=32 backing=retained-until-all-acks reuse=after-all-faults"));
    let actual:Vec<_>=serial.lines().filter(|s|s.starts_with("AluminOS: SMP-RETIRE ")).collect();
    if actual!=expected {return Err("missing or inconsistent every-CPU retirement-fault evidence".into());}
    Ok(())
}


pub fn validate_browser_shared(serial: &str) -> Result<(), String> {
    crate::owner_ledger::validate(serial)?;
    validate_topology(serial, 1)?;
    for marker in [
        "AluminOS: SMP-BROWSER-SHARED PASS owner=0 workers=0 executor=owner devices=retained",
        "AluminOS: SMP-BROWSER-SYNC mutex=true condvar=true rounds=1024",
        "AluminOS: SMP-HTTP-OWNER PASS worker=0 owner=0 headers=1 bytes=54 finish=1 nested=true",
        "AluminOS: SMP-HTTP-TERMINAL PASS published-before-notify=true",
        "AluminOS: SMP-HTTP-WORKER joined cpu=0 exit=0",
        "AluminOS: SMP-HTTP-SHUTDOWN PASS requests=0 callbacks=0 captures=retired source=retired worker=finished",
    ] {
        if serial.lines().filter(|line| *line == marker).count()!=1 {return Err(format!("missing shared-home evidence: {marker}"));}
    }
    validate_browser_threads(serial, &[0;4], 0)?;
    Ok(())
}

#[cfg(test)]
mod browser_shared_tests {
    #[test]
    fn shared_home_requires_real_threads_and_complete_retirement() {
        let mut serial = String::from("AluminOS: SMP BEGIN cpus=1\nAluminOS: SMP CPU id=0 online=true timer=true sgi=true\nAluminOS: SMP PASS cpus=1\nAluminOS: OWNER-LEDGER BEGIN v=1 live=64 vm=32\nAluminOS: OWNER-LEDGER ANON PASS zero=true pinned=true reuse=63 exact=true\nAluminOS: OWNER-LEDGER VM PASS mismatch-unpins=true protect=true exact=true\nAluminOS: OWNER-LEDGER RESERVATION PASS exports=true holes=rejected zero=true preserved=true pins=retired exact=true\nAluminOS: OWNER-LEDGER PASS\nAluminOS: TEST PASS\n");
        for marker in [
            "SMP-BROWSER-SHARED PASS owner=0 workers=0 executor=owner devices=retained",
            "SMP-BROWSER-SYNC mutex=true condvar=true rounds=1024",
            "SMP-HTTP-OWNER PASS worker=0 owner=0 headers=1 bytes=54 finish=1 nested=true",
            "SMP-HTTP-TERMINAL PASS published-before-notify=true",
            "SMP-HTTP-WORKER joined cpu=0 exit=0",
            "SMP-HTTP-SHUTDOWN PASS requests=0 callbacks=0 captures=retired source=retired worker=finished",
            "SMP-BROWSER-EXECUTOR owner=0 tasks=64 retired=64 remote-notify=0 waits=64",
        ] {serial += &format!("AluminOS: {marker}\n");}
        assert!(super::validate_browser_shared(&serial).is_err());
        for id in 0..4 {serial += &format!("AluminOS: SMP-BROWSER-WORKER id={id} home=0 tls={} identity={} rounds=128\n",100+id,200+id);}
        assert!(super::validate_browser_shared(&serial).is_ok());
        for (old,new) in [("home=0","home=1"),("tls=101","tls=100"),("identity=201","identity=200"),("waits=64","waits=63"),("retired=64","retired=63"),("remote-notify=0","remote-notify=64")] {
            assert!(super::validate_browser_shared(&serial.replace(old,new)).is_err());
        }
        for line in serial.lines().filter(|l|l.contains("SMP-BROWSER") || l.contains("SMP-HTTP")) {
            assert!(super::validate_browser_shared(&serial.replace(&format!("{line}\n"), "")).is_err());
            assert!(super::validate_browser_shared(&(serial.clone()+line+"\n")).is_err());
        }
    }
}


pub fn validate_http_stress(serial: &str) -> Result<(), String> {
    // Keep all existing real owner, pthread, IRQ, TLS and teardown requirements;
    // this profile substitutes orderly pending shutdown for the panic injection.
    let marker = "AluminOS: SMP-HTTP-STRESS PASS requests=10000 complete=8971 cancelled=997 shutdown=32 terminals=10000 owner=0";
    if serial.lines().filter(|line| *line == marker).count() != 1 {
        return Err("missing or duplicate 10k HTTP completion evidence".into());
    }
    if serial.contains("SMP-HTTP-OWNER-PANIC") || serial.contains("exit=42") {
        return Err("stress profile unexpectedly took panic path".into());
    }
    validate_browser_owner_mode(serial, true)
}

/// Reject incomplete/malformed deadline evidence; values are real guest ns.
pub fn validate_deadlines(serial: &str, cpus: usize) -> Result<(), String> {
    validate_topology(serial,cpus)?;
    let rows: Vec<_> = serial.lines().filter(|s|s.starts_with("AluminOS: DEADLINE ")).collect();
    if rows.len()!=7 || rows[6]!="AluminOS: DEADLINE PASS samples=600000 owner=0 producer=1 early=0" {
        return Err("missing or duplicate deadline evidence".into());
    }
    for (index,row) in rows[..6].iter().enumerate() {
        let fields: std::collections::BTreeMap<_,_> = row.split_whitespace().skip(2)
            .map(|s|s.split_once('=').ok_or("malformed deadline field")).collect::<Result<_,_>>()?;
        if fields.len()!=12 || fields.get("kind")!=Some(&if index==5 {"remote"} else {"timer"}) {
            return Err("unexpected deadline fields".into());
        }
        let value=|key: &str|fields.get(key).ok_or("missing deadline field")?.parse::<u64>().map_err(|_|"invalid deadline value");
        if value("us")? != [0,50,200,1000,5000,0][index] || value("n")?!=100_000 {
            return Err("incomplete deadline class".into());
        }
        for prefix in ["elapsed","late"] {
            let p50=value(&format!("{prefix}-p50"))?;let p99=value(&format!("{prefix}-p99"))?;let max=value(&format!("{prefix}-max"))?;
            if p50>p99 || p99>max {return Err("unordered deadline quantiles".into());}
        }
        let max=value("late-max")?;
        if value("late-total")?<max || u128::from(value("late-total")?)>u128::from(max)*100_000 {
            return Err("invalid deadline total".into());
        }
        if index==5 && (value("wfi")?<100_000 || value("sgi")?==0) {return Err("remote owner did not idle/wake".into());}
    }
    Ok(())
}

#[cfg(test)]
mod deadline_tests {
    use super::*;
    #[test]
    fn rejects_missing_classes_samples_and_unparked_remote() {
        let mut serial="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for cpu in 0..4 {serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");}
        serial+="AluminOS: SMP PASS cpus=4\n";
        assert!(validate_deadlines(&serial,4).is_err());
        for (i,us) in [0,50,200,1000,5000,0].into_iter().enumerate() {
            serial+=&format!("AluminOS: DEADLINE kind={} us={us} n=100000 elapsed-p50=1 elapsed-p99=2 elapsed-max=3 late-p50=1 late-p99=2 late-max=3 late-total=200000 wfi=100000 sgi=100000\n",if i==5 {"remote"} else {"timer"});
        }
        serial+="AluminOS: DEADLINE PASS samples=600000 owner=0 producer=1 early=0\n";
        assert!(validate_deadlines(&serial,4).is_ok());
        for (old,new) in [("n=100000","n=99999"),("us=50 ","us=51 "),("late-p99=2","late-p99=4"),("late-total=200000","late-total=400000"),("wfi=100000","wfi=99999"),("sgi=100000","sgi=0")] {
            assert!(validate_deadlines(&serial.replace(old,new),4).is_err());
        }
        for row in serial.lines().filter(|s|s.starts_with("AluminOS: DEADLINE ")) {
            assert!(validate_deadlines(&serial.replace(&format!("{row}\n"),""),4).is_err());
            assert!(validate_deadlines(&(serial.clone()+row+"\n"),4).is_err());
        }
    }
}
