//! Stage-one evidence requires actual delivery on every admitted CPU.
pub fn validate(serial: &str) -> Result<(), String> {
    validate_topology(serial,4)
}
pub fn validate_topology(serial: &str, cpus: usize) -> Result<(), String> {
    validate_topology_with_admission(serial, cpus, false)
}
fn validate_topology_with_admission(serial: &str, cpus: usize, online: bool) -> Result<(), String> {
    if !(2..=64).contains(&cpus) {return Err("unsupported CPU count".into());}
    let mut expected = vec![format!("AluminOS: SMP BEGIN cpus={cpus}")];
    if online {
        let mask = u64::MAX >> (64 - cpus);
        expected.push(format!("AluminOS: SMP ONLINE cpus={cpus} mask={mask:#x}"));
    }
    for cpu in 0..cpus {
        expected.push(format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true"));
    }
    expected.push(format!("AluminOS: SMP PASS cpus={cpus}"));
    let observed: Vec<_> = serial.lines().filter(|line| {
        line.starts_with("AluminOS: SMP ") && !line.starts_with("AluminOS: SMP TIERS ")
    }).collect();
    let matches_expected = observed.len() == expected.len()
        && observed.iter().zip(expected.iter()).all(|(obs, exp)| {
            if online && exp.starts_with("AluminOS: SMP ONLINE ") {
                *obs == exp.as_str()
                    || obs.strip_prefix(exp.as_str()).is_some_and(|rest| rest.starts_with(" hybrid="))
            } else {
                *obs == exp.as_str()
            }
        });
    if !serial.ends_with('\n') || serial.contains("FAIL") || !matches_expected {
        return Err("missing, failed, duplicate or reordered per-CPU SMP evidence".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn topology_evidence_must_match_requested_cpu_count() {
        for cpus in [2, 3, 4, 8, 64] {
            let mut serial = format!("AluminOS: SMP BEGIN cpus={cpus}\n");
            for cpu in 0..cpus {
                serial += &format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");
            }
            serial += &format!("AluminOS: SMP PASS cpus={cpus}\n");
            assert!(validate_topology(&serial, cpus).is_ok());
            assert!(validate_topology(&serial, cpus - 1).is_err());
            assert!(validate_topology(&serial.replace("sgi=true", "sgi=false"), cpus).is_err());
        }
        for invalid in [0, 1, 65] { assert!(validate_topology("", invalid).is_err()); }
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
        let with_tiers = format!("AluminOS: SMP TIERS cpus=4 p=0 e=4 lpe=0 web_home=Some(3)\n{valid}");
        assert!(validate(&with_tiers).is_ok());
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
    let mut heap = serial.lines().filter(|line| line.starts_with("AluminOS: SMP-HEAP "));
    let (baseline, restored) = heap.next().and_then(|line| line.strip_prefix(
        "AluminOS: SMP-HEAP PASS cpus=4 rounds=256 allocations=2048 alignment=256 baseline="))
        .and_then(|fields| fields.split_once(" restored=")).ok_or("missing SMP heap reclamation")?;
    let baseline: u64 = baseline.parse().map_err(|_| "invalid baseline heap usage")?;
    let restored: u64 = restored.parse().map_err(|_| "invalid restored heap usage")?;
    if heap.next().is_some() || restored != baseline || baseline == 0 {
        return Err("invalid SMP heap reclamation".into());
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
        markers.push("AluminOS: SMP-HEAP PASS cpus=4 rounds=256 allocations=2048 alignment=256 baseline=4096 restored=4096".into());
        let valid=boot.clone()+&markers.join("\n")+"\nAluminOS: TEST PASS\n";
        assert!(validate_memory(&valid).is_ok());
        for index in 0..markers.len() {
            let mut missing=markers.clone();missing.remove(index);
            assert!(validate_memory(&(boot.clone()+&missing.join("\n")+"\n")).is_err());
            let mut duplicate=markers.clone();duplicate.insert(index,markers[index].clone());
            assert!(validate_memory(&(boot.clone()+&duplicate.join("\n")+"\n")).is_err());
        }
        for (from,to) in [("unmap-faults=1024","unmap-faults=1023"),("backing=restored","backing=leaked"),("owners=0","owners=1"),("restored=4096","restored=4112")] {
            assert!(validate_memory(&valid.replace(from,to)).is_err());
        }
    }
}

/// Stage3 requires real scheduler execution, remote wake/idle and a million
/// completed wake iterations. Bring-up alone is an intentional red observation.
pub fn validate_scheduler(serial: &str) -> Result<(), String> {
    validate_arm_scheduler(serial, 1_000_000, "AluminOS: SMP-SCHEDULER PASS cpus=4 affinity=fixed tls=isolated joins=complete")
}

fn validate_arm_scheduler(serial: &str, iterations: u64, supervisor: &str) -> Result<(), String> {
    validate(serial)?;
    let wake = format!("AluminOS: SMP-WAKE PASS iterations={iterations} lost=0 idle=sgi deadline=timer");
    for marker in ["AluminOS: SMP-TRANSFER PASS tasks=4 remote=3 creator=cpu0 owners=send home=fixed", supervisor, &wake] {
        if serial.lines().filter(|line| *line == marker).count() != 1 {
            return Err(format!("missing or duplicate scheduler evidence: {marker}"));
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
        if v[0] != cpu as u64 || v[1] != iterations / 4 || v[2] != 1 || v[3] == 0 || v[4] > v[3]
            || v[5] == 0 || v[6] == 0 || v[7] == 0 || v[4] > v[7] {
            return Err("inconsistent scheduler CPU evidence".into());
        }
        idle_sgi = idle_sgi.checked_add(v[4]).ok_or("idle count overflow")?;
    }
    if idle_sgi == 0 { return Err("no SGI idle wake evidence".into()); }
    let latencies: Vec<_> = serial.lines().filter(|l| l.starts_with("AluminOS: SMP-WAKE LATENCY ")).collect();
    if latencies.len() != 1 { return Err("missing or duplicate wake latency".into()); }
    let v = numbers(latencies[0], "AluminOS: SMP-WAKE LATENCY ", &["count", "min-ns", "max-ns", "sum-ns"])?;
    if v[0] != iterations || v[1] > v[2] || (v[3] as u128) < v[0] as u128 * v[1] as u128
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
pub fn validate_personality_records(serial: &str, arch: crate::Arch) -> Result<(), String> {
    match arch {
        crate::Arch::X86_64 => validate_x86_scheduler(serial)?,
        crate::Arch::Aarch64 => {
            validate_arm_scheduler(serial, 4096, "AluminOS: SMP-HOMES PASS cpus=4 current=authenticated remote=target-only replacement=rejected owners=joined")?;
            if serial.lines().filter(|line| *line == "AluminOS: SMP-HANDOFF PASS tasks=4 remote=3 queue=bounded epoch=published notify=sgi owners=joined").count() != 1 {
                return Err("missing native home submission and join".into());
            }
        }
    }
    let mut records = serial.lines().filter(|line| line.starts_with("AluminOS: SMP-RECORDS "));
    for cpu in 0..4 {
        let prefix = format!("AluminOS: SMP-RECORDS CPU id={cpu} ticks=");
        let row = records.next().and_then(|line| line.strip_prefix(&prefix));
        let (ticks, frequency) = row.and_then(|line| line.split_once(" frequency=")).ok_or("missing CPU record timing")?;
        if [ticks, frequency].iter().any(|value| !matches!(value.parse::<u64>(), Ok(1..))) {
            return Err("invalid CPU record timing".into());
        }
    }
    if records.next() != Some("AluminOS: SMP-RECORDS PASS cpus=4 rounds=256 reserved=exclusive editing=visible owners=retired") || records.next().is_some() {
        return Err("missing or duplicate record ownership verdict".into());
    }
    Ok(())
}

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
pub fn validate_host(serial:&str, arch:super::Arch)->Result<(),String>{
    let topology: String = serial.lines().filter(|line| ["AluminOS: SMP BEGIN ", "AluminOS: SMP CPU ", "AluminOS: SMP PASS "]
        .iter().any(|prefix| line.starts_with(prefix))).map(|line| format!("{line}\n")).collect();
    validate(&topology)?;
    let lease = "AluminOS: SMP-HOST RD-LEASE PASS home=2 bytes=65536 duplicate=rejected";
    if serial.lines().filter(|line| *line == lease).count() != usize::from(arch == super::Arch::Aarch64) {
        return Err("unexpected ARM redistributor lease evidence".into());
    }
    if arch == super::Arch::X86_64 {
        for cpu in 0..4 {
            let prefix = format!("AluminOS: X86-SMP CPU id={cpu} ");
            if serial.lines().filter(|line| line.starts_with(&prefix) && line.ends_with(" irq-stack=private")).count() != 1 {
                return Err("missing or duplicate x86 private IRQ stack evidence".into());
            }
        }
    }
    for marker in [
        "AluminOS: SMP-REQUESTS PASS accepted=4 terminals=4 data=1 body-identity=retained capacity=input+output panic-drops=2 cancel=peer completion=peer stale=rejected retirement=worker+delivery",
        "AluminOS: SMP-OPERATION PASS home=2 caught=1 drops=1 success=2 unwind-peers=0,1,3 terminal=42 joined=4",
        "AluminOS: SMP-HOST PASS cpus=4 shared=real primary-runtime=retained",
        "AluminOS: SMP-HOST-IRQ PASS primary-sgi=delivered secondary-timers=delivered",
        "AluminOS: SMP-HOST service destination home=2 stopped=rejected",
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
    fn arm(s:&str)->Result<(),String>{validate_host(s,crate::Arch::Aarch64)}
    #[test]
    fn host_requires_real_primary_and_each_secondary_service_record(){
        let mut s="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for id in 0..4{s+=&format!("AluminOS: SMP CPU id={id} online=true timer=true sgi=true\n");}
        s+="AluminOS: SMP PASS cpus=4\n";
        assert!(arm(&s).is_err());
        s+="AluminOS: SMP-HOST PASS cpus=4 shared=real primary-runtime=retained\nAluminOS: SMP-HOST-IRQ PASS primary-sgi=delivered secondary-timers=delivered\n";
        assert!(arm(&s).is_err());
        for id in 0..4{s+=&format!("AluminOS: SMP-HOST CPU id={id} rounds=64 maps=64 protects=128 unmaps=64 ns=1000\n");}
        assert!(arm(&s).is_err());
        s+="AluminOS: SMP-REQUESTS PASS accepted=4 terminals=4 data=1 body-identity=retained capacity=input+output panic-drops=2 cancel=peer completion=peer stale=rejected retirement=worker+delivery\n";
        s+="AluminOS: SMP-OPERATION PASS home=2 caught=1 drops=1 success=2 unwind-peers=0,1,3 terminal=42 joined=4\n";
        s+="AluminOS: SMP-HOST-SCHEDULER PASS cpus=4 receipts=1024 home=authenticated tls=restored joined=4\n";
        s+="AluminOS: SMP-HOST RD-LEASE PASS home=2 bytes=65536 duplicate=rejected\nAluminOS: SMP-HOST service destination home=2 stopped=rejected\n";
        assert!(arm(&s).is_ok());
        let mut x86 = s.replace("AluminOS: SMP-HOST RD-LEASE PASS home=2 bytes=65536 duplicate=rejected\n", "");
        assert!(validate_host(&x86,crate::Arch::X86_64).is_err());
        for cpu in 0..4 { x86 += &format!("AluminOS: X86-SMP CPU id={cpu} apic={cpu} timer=1 ipi=1 mode=xapic irq-stack=private\n"); }
        assert!(validate_host(&x86,crate::Arch::X86_64).is_ok());
        assert!(arm(&s.replace("ns=1000","ns=0")).is_err());
        assert!(arm(&s.replace("maps=64","maps=63")).is_err());
        for line in s.lines().filter(|l|l.starts_with("AluminOS: SMP-HOST")){
            assert!(arm(&s.replace(&format!("{line}\n"),"")).is_err());
            assert!(arm(&(s.clone()+line+"\n")).is_err());
        }
    }
}

/// Focused immutable-archive image, never a full browser acceptance run.
pub fn validate_foreign(serial:&str)->Result<(),String>{
    validate_topology_with_admission(serial, 4, true)?;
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
        let mut serial="AluminOS: SMP BEGIN cpus=4\nAluminOS: SMP ONLINE cpus=4 mask=0xf\n".to_owned();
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
    validate_topology_with_admission(serial, 4, true)?;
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
    validate_browser_threads(serial, &[&[1,2,1,2], &[1,2,3,1]], 64)?;
    let idle:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: SMP-BROWSER-IDLE ")).collect();
    if idle.len()!=1{return Err("missing primary browser WFI/SGI evidence".into());}
    let (wfi,sgi)=idle[0].strip_prefix("AluminOS: SMP-BROWSER-IDLE wfi=").and_then(|s|s.split_once(" sgi=")).ok_or("invalid primary idle counts")?;
    let wfi=wfi.parse::<u64>().map_err(|_|"invalid primary WFI")?;let sgi=sgi.parse::<u64>().map_err(|_|"invalid primary SGI")?;
    if wfi<64 || sgi==0 || sgi>wfi{return Err("incomplete primary WFI/SGI wake".into());}
    Ok(())
}

fn validate_browser_threads(serial: &str, allowed_homes: &[&[usize;4]], remote_notify: u64) -> Result<(),String>{
    let notification="AluminOS: SMP-BROWSER-NOTIFY PASS enqueues=64 sources=64 distinguished=true";
    if serial.lines().filter(|line|*line==notification).count()!=1{return Err("missing distinct enqueue/source wake regression".into());}
    let workers:Vec<_>=serial.lines().filter(|l|l.starts_with("AluminOS: SMP-BROWSER-WORKER ")).collect();
    if workers.len()!=4{return Err("missing or duplicate actual browser workers".into());}
    let mut tls_seen=Vec::new();let mut ids=Vec::new();let mut actual_homes=[0usize;4];
    for (id,line) in workers.iter().enumerate(){
        let prefix=format!("AluminOS: SMP-BROWSER-WORKER id={id} home=");
        let (home_str,rest)=line.strip_prefix(&prefix).and_then(|s|s.split_once(" tls=")).ok_or("invalid browser worker placement")?;
        let home=home_str.parse::<usize>().map_err(|_|"invalid browser worker home")?;
        actual_homes[id]=home;
        let (tls,identity)=rest.strip_suffix(" rounds=128").and_then(|s|s.split_once(" identity=")).ok_or("invalid browser worker placement")?;
        let tls=tls.parse::<u64>().map_err(|_|"invalid browser TLS")?;
        let identity=identity.parse::<u64>().map_err(|_|"invalid browser identity")?;
        if tls==0 || identity==0 || tls_seen.contains(&tls) || ids.contains(&identity){return Err("nonexclusive browser worker TLS/identity".into());}
        tls_seen.push(tls);ids.push(identity);
    }
    if !allowed_homes.iter().any(|expected| *expected == &actual_homes) {
        return Err("invalid browser worker placement".into());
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
        let mut serial=String::from("AluminOS: SMP BEGIN cpus=4\nAluminOS: SMP ONLINE cpus=4 mask=0xf\n");
        for cpu in 0..4{serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");}
        serial+="AluminOS: SMP PASS cpus=4\nAluminOS: OWNER-LEDGER BEGIN v=1 live=64 vm=32\nAluminOS: OWNER-LEDGER ANON PASS zero=true pinned=true reuse=63 exact=true\nAluminOS: OWNER-LEDGER VM PASS mismatch-unpins=true protect=true exact=true\nAluminOS: OWNER-LEDGER RESERVATION PASS exports=true holes=rejected zero=true preserved=true pins=retired exact=true\nAluminOS: OWNER-LEDGER PASS\nAluminOS: TEST PASS\n";
        assert!(validate_browser_owner(&serial).is_err());
        serial+="AluminOS: SMP-HTTP-TERMINAL PASS published-before-notify=true\nAluminOS: SMP-HTTP-OWNER-PANIC PASS worker=2 owner=0 unwind=true destroyed=true peers=0,1,3 terminal=8 rejected=true\nAluminOS: SMP-HTTP-OWNER PASS worker=2 owner=0 headers=1 bytes=54 finish=1 nested=true\nAluminOS: SMP-HTTP-SHUTDOWN PASS requests=0 callbacks=0 captures=retired source=retired worker=finished\nAluminOS: SMP-HTTP-WORKER joined cpu=2 exit=42\nAluminOS: SMP-BROWSER-OWNER PASS owner=0 workers=1,2,3 executor=owner devices=retained\nAluminOS: SMP-BROWSER-EXECUTOR owner=0 tasks=64 retired=64 remote-notify=64 waits=64\nAluminOS: SMP-BROWSER-NOTIFY PASS enqueues=64 sources=64 distinguished=true\nAluminOS: SMP-BROWSER-IDLE wfi=64 sgi=64\nAluminOS: SMP-BROWSER-SYNC mutex=true condvar=true rounds=1024\nAluminOS: SMP-BROWSER-CONSOLE PASS stdout=peer diagnostic=held progress=true\n";
        for id in 0..4{serial+=&format!("AluminOS: SMP-BROWSER-WORKER id={id} home={} tls={} identity={} rounds=128\n",1+id%3,100+id,200+id);}
        assert!(validate_browser_owner(&serial).is_ok());
        // With web_home=Some(3) reserving CPU 3, general browser workers round-robin across CPUs 1 and 2.
        let reserved_web = serial
            .replace("id=2 home=3", "id=2 home=1")
            .replace("id=3 home=1", "id=3 home=2");
        assert!(validate_browser_owner(&reserved_web).is_ok());
        let stress_marker="AluminOS: SMP-HTTP-STRESS PASS requests=10000 complete=8971 cancelled=997 shutdown=32 terminals=10000 owner=0";
        let stress=String::from("AluminOS: SMP-HTTP-EXT4 PASS batch=0 readers=2 joined=2\nAluminOS: SMP-HTTP-HEAP warm=100 peak=300 retired=110\n")+&serial.replace("AluminOS: SMP-HTTP-OWNER-PANIC PASS worker=2 owner=0 unwind=true destroyed=true peers=0,1,3 terminal=8 rejected=true",stress_marker)
            .replace("SMP-HTTP-WORKER joined cpu=2 exit=42","SMP-HTTP-WORKER joined cpu=2 exit=0");
        assert!(super::validate_http_stress(&stress).is_ok());
        assert!(super::validate_http_stress(&serial).is_err());
        for (old,new) in [("readers=2 joined=2","readers=2 joined=1"),("peak=300","peak=110"),("terminals=10000","terminals=9999"),("cancelled=997","cancelled=0"),("shutdown=32","shutdown=0"),("exit=0","exit=42")] {
            assert!(super::validate_http_stress(&stress.replace(old,new)).is_err());
        }
        assert!(super::validate_http_stress(&(stress.clone()+stress_marker+"\n")).is_err());
        for (old,new) in [("home=3","home=0"),("tls=101","tls=100"),("identity=201","identity=200"),("waits=64","waits=63"),("sources=64","sources=63"),("remote-notify=64","remote-notify=63"),("retired=64","retired=63"),("wfi=64","wfi=63"),("sgi=64","sgi=0"),("sgi=64","sgi=65")]{assert!(validate_browser_owner(&serial.replace(old,new)).is_err());}
        for line in serial.lines().filter(|l|l.starts_with("AluminOS: SMP-BROWSER")){
            assert!(validate_browser_owner(&serial.replace(&format!("{line}\n"),"")).is_err());
            assert!(validate_browser_owner(&(serial.clone()+line+"\n")).is_err());
        }
    }
}

/// Application-independent runtime: two real Send tasks per discovered home.
pub fn validate_runtime(serial: &str, cpus: usize) -> Result<(), String> {
    validate_topology_with_admission(serial, cpus, true)?;
    let mut expected = Vec::new();
    for cpu in 0..cpus {
        expected.push(format!("AluminOS: SMP-RUNTIME PREEMPT id={cpu} no-yield=true integer=true fp=true"));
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
        for cpus in [2,3,4,8] {
            let mask = u64::MAX >> (64 - cpus);
            let mut serial=format!("AluminOS: SMP BEGIN cpus={cpus}\nAluminOS: SMP ONLINE cpus={cpus} mask={mask:#x}\n");
            for cpu in 0..cpus {serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");}
            serial+=&format!("AluminOS: SMP PASS cpus={cpus}\n");
            assert!(validate_runtime(&serial,cpus).is_err());
            for cpu in 0..cpus {
                serial+=&format!("AluminOS: SMP-RUNTIME PREEMPT id={cpu} no-yield=true integer=true fp=true\n");
                serial+=&format!("AluminOS: SMP-RUNTIME CPU id={cpu} tasks=2 rounds=256 joins=2 maps=256 protects=512 unmaps=256\n");
            }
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
            for (old,new) in [("joins=2","joins=1"),("rounds=256","rounds=255"),("unmaps=256","unmaps=255"),("fixed=true","fixed=false"),("backing=restored","backing=leaked"),("no-yield=true","no-yield=false"),("integer=true","integer=false"),("fp=true","fp=false")] {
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
    let ext4 = "AluminOS: SMP-HTTP-EXT4 PASS batch=0 readers=2 joined=2";
    if serial.lines().filter(|line| *line == ext4).count() != 1 {
        return Err("missing or duplicate concurrent ext4 reader evidence".into());
    }
    let mut samples = serial.lines().filter_map(|line| line.strip_prefix("AluminOS: SMP-HTTP-HEAP "));
    let sample = samples.next().ok_or("missing stress heap sample")?;
    let mut fields = sample.split_whitespace();
    let mut value = |key| fields.next().and_then(|field| field.strip_prefix(key))
        .and_then(|bytes| bytes.parse::<usize>().ok()).ok_or("invalid stress heap sample");
    let warm = value("warm=")?;
    let peak = value("peak=")?;
    let retired = value("retired=")?;
    if samples.next().is_some() || fields.next().is_some() || warm == 0 || retired == 0 || peak <= warm || peak <= retired {
        return Err("stress workload did not demonstrate heap recovery".into());
    }
    validate_browser_owner_mode(serial, true)
}

/// Reject incomplete/malformed deadline evidence; values are real guest ns.
pub fn validate_deadlines(serial: &str, cpus: usize) -> Result<(), String> {
    validate_topology_with_admission(serial, cpus, true)?;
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
        let mut serial="AluminOS: SMP BEGIN cpus=4\nAluminOS: SMP ONLINE cpus=4 mask=0xf\n".to_owned();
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

/// x86 additionally retains numerical delivery and actual private-IST evidence.
pub fn validate_x86(serial: &str) -> Result<(), String> {
    validate(serial)?;validate_x86_cpus(serial)
}
fn validate_x86_cpus(serial:&str)->Result<(),String>{
    let lines:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: X86-SMP ")).collect();
    if lines.len()!=4 {return Err("missing x86 per-CPU IRQ/IST evidence".into());}
    let mut identities=std::collections::BTreeSet::new();
    for (cpu,line) in lines.into_iter().enumerate() {
        let fields:Vec<_>=line.split_whitespace().collect();
        if fields.len()!=9 || fields[..3]!=["AluminOS:","X86-SMP","CPU"]
            || fields[3]!=format!("id={cpu}") || fields[8]!="irq-stack=private"
            || !matches!(fields[7],"mode=xapic"|"mode=x2apic") {return Err("invalid x86 CPU evidence".into());}
        let number=|field:&str,prefix:&str|->Result<u64,String>{field.strip_prefix(prefix).ok_or("missing field")?.parse().map_err(|_|"non-numeric IRQ evidence".into())};
        let apic=number(fields[4],"apic=")?;
        if apic>u64::from(u32::MAX) || !identities.insert(apic)
            || number(fields[5],"timer=")?==0 || number(fields[6],"ipi=")?==0 {return Err("missing real x86 IRQ or duplicate APIC".into());}
    }
    Ok(())
}
#[cfg(test)]
mod x86_tests {
    use super::*;
    #[test]
    fn x86_requires_numerical_delivery_distinct_ids_and_private_ist_on_every_cpu() {
        let mut boot="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for cpu in 0..4 {boot+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\n");}
        boot+="AluminOS: SMP PASS cpus=4\n";
        assert!(validate_x86(&boot).is_err());
        let mut serial=boot.clone();
        for cpu in 0..4 {serial+=&format!("AluminOS: X86-SMP CPU id={cpu} apic={cpu} timer=1 ipi=2 mode=xapic irq-stack=private\n");}
        validate_x86(&serial).unwrap();
        for (from,to) in [("timer=1","timer=0"),("ipi=2","ipi=0"),("irq-stack=private","irq-stack=shared"),("apic=3","apic=2"),("id=3 apic","id=2 apic"),("mode=xapic","mode=unknown")] {
            assert!(validate_x86(&serial.replace(from,to)).is_err(),"{from}");
        }
        for cpu in 0..4 {
            let prefix=format!("AluminOS: X86-SMP CPU id={cpu} ");
            let missing=serial.lines().filter(|line|!line.starts_with(&prefix)).collect::<Vec<_>>().join("\n")+"\n";
            assert!(validate_x86(&missing).is_err());
        }
    }
}

/// Every CPU must receive shootdown NMIs while ordinary IRQs remain masked;
/// all four homes initiate an epoch, with private NMI IST evidence.
pub fn validate_x86_tlb(serial:&str)->Result<(),String> {
    validate_x86(serial)?;
    let lines:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: X86-TLB ")).collect();
    if lines.len()!=5 || lines[4]!="AluminOS: X86-TLB PASS cpus=4 epochs=4 initiators=all masked=true" {
        return Err("missing masked NMI shootdown completion".into());
    }
    for (cpu,line)in lines[..4].iter().enumerate(){
        let fields:Vec<_>=line.split_whitespace().collect();
        if fields.len()!=8 || fields[..3]!=["AluminOS:","X86-TLB","CPU"] || fields[3]!=format!("id={cpu}")
            || fields[5..]!=["epochs=4","masked=true","nmi-stack=private"]
            || fields[4].strip_prefix("nmi=").and_then(|n|n.parse::<u64>().ok()).is_none_or(|n|n<3){
            return Err("missing real masked shootdown/private NMI stack".into());
        }
    }
    Ok(())
}
#[cfg(test)]
mod x86_tlb_tests {
    use super::*;
    #[test]
    fn masked_shootdown_gate_rejects_bringup_only_and_incomplete_cpu_evidence() {
        let mut serial="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for cpu in 0..4 {serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\nAluminOS: X86-SMP CPU id={cpu} apic={cpu} timer=1 ipi=2 mode=xapic irq-stack=private\n");}
        serial+="AluminOS: SMP PASS cpus=4\n";
        assert!(validate_x86_tlb(&serial).is_err());
        for cpu in 0..4 {serial+=&format!("AluminOS: X86-TLB CPU id={cpu} nmi=3 epochs=4 masked=true nmi-stack=private\n");}
        serial+="AluminOS: X86-TLB PASS cpus=4 epochs=4 initiators=all masked=true\n";
        validate_x86_tlb(&serial).unwrap();
        for (from,to)in[("nmi=3","nmi=2"),("masked=true","masked=false"),("epochs=4","epochs=3"),("nmi-stack=private","nmi-stack=shared"),("id=3 nmi","id=2 nmi")] {
            assert!(validate_x86_tlb(&serial.replace(from,to)).is_err(),"{from}");
        }
        for cpu in 0..4 {
            let prefix=format!("AluminOS: X86-TLB CPU id={cpu} ");
            let missing=serial.lines().filter(|line|!line.starts_with(&prefix)).collect::<Vec<_>>().join("\n")+"\n";
            assert!(validate_x86_tlb(&missing).is_err());
        }
    }
}

pub fn validate_x86_memory(serial:&str)->Result<(),String> {
    validate_x86_tlb(serial)?;
    let lines:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: X86-MEM ")).collect();
    if lines.len()!=6 {return Err("missing four-CPU x86 mapping/fault evidence".into());}
    for (cpu,line)in lines[..4].iter().enumerate(){
        let expected=format!("AluminOS: X86-MEM CPU id={cpu} allocations=256 maps=256 protects=512 unmaps=256 primed=1024 ro-faults=1024 rw-restored=1024 unmap-faults=1024");
        if *line!=expected {return Err("incomplete x86 map/protect/unmap/fault counts".into());}
    }
    let wait=lines[4].strip_prefix("AluminOS: X86-MEM WAIT nmi-while-locked=")
        .and_then(|line|line.strip_suffix(" forced-interleaving=true")).and_then(|n|n.parse::<u64>().ok());
    if wait.is_none_or(|n|n==0){return Err("missing masked mapping-lock NMI interleaving".into());}
    let suffix=lines[5].strip_prefix("AluminOS: X86-MEM PASS cpus=4 rounds=256 backing=restored owner=shared transactions=").ok_or("missing shared owner/backing retirement")?;
    let (transactions,contended)=suffix.split_once(" contended=").ok_or("missing owner metrics")?;
    if transactions.parse::<u64>().ok()!=Some(4096) || contended.parse::<u64>().ok().is_none_or(|n|n==0||n>4096){return Err("missing actual contended shared transactions".into());}
    Ok(())
}

/// An expected-failure image must prove stale access despite a completed ACK;
/// timeout, missing ACK, unrelated panic or a merely short workload cannot pass.
pub fn validate_x86_negative(serial:&str)->Result<(),String> {
    let marker="AluminOS: X86-MEM NEGATIVE detected=true cpu=2 expected=translation-fault observed=read ack=completed backing=retained";
    if serial.lines().filter(|line|*line==marker).count()!=1
        || serial.lines().filter(|line|line.contains("FAIL")).collect::<Vec<_>>() != ["AluminOS: SMP FAIL deliberately skipped shootdown image","AluminOS: TEST FAIL"] {
        return Err("missing actual skipped-shootdown stale translation failure".into());
    }
    let base=serial.lines().filter(|line|
        line.starts_with("AluminOS: X86-SMP ")||line.starts_with("AluminOS: X86-TLB ")
        ||line.starts_with("AluminOS: SMP BEGIN ")||line.starts_with("AluminOS: SMP CPU ")||line.starts_with("AluminOS: SMP PASS ")
    ).collect::<Vec<_>>().join("\n")+"\n";
    validate_x86_tlb(&base)
}
#[cfg(test)]
mod x86_memory_tests {
    use super::*;
    fn base()->String {
        let mut serial="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for cpu in 0..4 {serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\nAluminOS: X86-SMP CPU id={cpu} apic={cpu} timer=1 ipi=3 mode=xapic irq-stack=private\nAluminOS: X86-TLB CPU id={cpu} nmi=3 epochs=4 masked=true nmi-stack=private\n");}
        serial+="AluminOS: SMP PASS cpus=4\nAluminOS: X86-TLB PASS cpus=4 epochs=4 initiators=all masked=true\n";serial
    }
    #[test]
    fn x86_memory_requires_every_real_fault_and_actual_locked_nmi_interleaving() {
        let mut serial=base();
        for cpu in 0..4 {serial+=&format!("AluminOS: X86-MEM CPU id={cpu} allocations=256 maps=256 protects=512 unmaps=256 primed=1024 ro-faults=1024 rw-restored=1024 unmap-faults=1024\n");}
        serial+="AluminOS: X86-MEM WAIT nmi-while-locked=33 forced-interleaving=true\nAluminOS: X86-MEM PASS cpus=4 rounds=256 backing=restored owner=shared transactions=4096 contended=32\n";
        validate_x86_memory(&serial).unwrap();
        assert!(validate_x86_memory(&base()).is_err());
        for (from,to)in[("rounds=256","rounds=8"),("primed=1024","primed=1023"),("ro-faults=1024","ro-faults=0"),("rw-restored=1024","rw-restored=1023"),("unmap-faults=1024","unmap-faults=1023"),("backing=restored","backing=retained"),("transactions=4096","transactions=4095"),("contended=32","contended=0"),("nmi-while-locked=33","nmi-while-locked=0"),("forced-interleaving=true","forced-interleaving=false")] {
            assert!(validate_x86_memory(&serial.replace(from,to)).is_err(),"{from}");
        }
    }
    #[test]
    fn negative_requires_stale_access_after_ack_instead_of_arbitrary_failure() {
        let serial=base()+"AluminOS: X86-MEM NEGATIVE detected=true cpu=2 expected=translation-fault observed=read ack=completed backing=retained\nAluminOS: SMP FAIL deliberately skipped shootdown image\nAluminOS: TEST FAIL\n";
        validate_x86_negative(&serial).unwrap();
        for (from,to)in[("detected=true","detected=false"),("observed=read","observed=other"),("ack=completed","ack=timeout"),("backing=retained","backing=released"),("deliberately skipped shootdown image","unrelated failure"),("TEST FAIL","TEST PASS")] {
            assert!(validate_x86_negative(&serial.replace(from,to)).is_err(),"{from}");
        }
    }
}

/// x86 gate retains correctness counts only; TCG timings are no performance proof.
pub fn validate_x86_scheduler(serial:&str)->Result<(),String>{
    validate_x86_tlb(serial)?;
    let masks:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: X86-MASK ")).collect();
    if masks.len()!=4{return Err("missing local IRQ-token hardware proof".into());}
    for (cpu,row) in masks.iter().enumerate(){if *row!=format!("AluminOS: X86-MASK CPU id={cpu} wrong-cpu=rejected stale=rejected order=rejected if=restored depth=0"){return Err("invalid hardware IRQ-token rejection".into());}}
    let rows:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: X86-SCHED ")).collect();
    if rows.len()!=5{return Err("missing four x86 home scheduler rows".into());}
    let mut idle_ipi=0u64;
    for (cpu,line) in rows[..4].iter().enumerate(){
        let fields:Vec<_>=line.split_whitespace().collect();
        if fields.len()!=11||fields[..3]!=["AluminOS:","X86-SCHED","CPU"]{return Err("malformed x86 scheduler row".into());}
        let mut values=Vec::new();
        for (field,key) in fields[3..].iter().zip(["id=","receipts=","timed=","hlt=","hlt-ipi=","notifications=","timer-irqs=","ipi-irqs="]){
            values.push(field.strip_prefix(key).ok_or("wrong scheduler field")?.parse::<u64>().map_err(|_|"invalid scheduler count")?);
        }
        if values[0]!=cpu as u64||values[1]!=250_000||values[2]!=1||values[3]==0||values[4]>values[3]||values[5]==0||values[6]==0||values[7]==0||values[4]>values[7]{return Err("inconsistent x86 home wake/deadline evidence".into());}
        idle_ipi=idle_ipi.checked_add(values[4]).ok_or("idle overflow")?;
    }
    if idle_ipi==0||rows[4]!="AluminOS: X86-SCHED PASS cpus=4 homes=shared affinity=fixed tls=isolated joins=complete transfers=4 remote=3 backing=restored"{return Err("incomplete home/HLT/IPI proof".into());}
    if serial.lines().filter(|line|line.starts_with("AluminOS: X86-WAKE ")).collect::<Vec<_>>()!=["AluminOS: X86-WAKE PASS iterations=1000000 lost=0 idle=hlt-ipi deadline=tsc-deadline"]{return Err("missing million x86 wake proof".into());}Ok(())
}
#[cfg(test)]
mod x86_scheduler_tests{
    use super::*;
    fn serial()->String{
        let mut serial="AluminOS: SMP BEGIN cpus=4\n".to_owned();
        for cpu in 0..4 {serial+=&format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true\nAluminOS: X86-SMP CPU id={cpu} apic={cpu} timer=2 ipi=10 mode=xapic irq-stack=private\nAluminOS: X86-TLB CPU id={cpu} nmi=3 epochs=4 masked=true nmi-stack=private\n");}
        serial+="AluminOS: SMP PASS cpus=4\nAluminOS: X86-TLB PASS cpus=4 epochs=4 initiators=all masked=true\n";
        for cpu in 0..4{serial+=&format!("AluminOS: X86-SCHED CPU id={cpu} receipts=250000 timed=1 hlt=10 hlt-ipi=9 notifications=10 timer-irqs=1 ipi-irqs=10\n");}
        for cpu in 0..4{serial+=&format!("AluminOS: X86-MASK CPU id={cpu} wrong-cpu=rejected stale=rejected order=rejected if=restored depth=0\n");}
        serial+="AluminOS: X86-SCHED PASS cpus=4 homes=shared affinity=fixed tls=isolated joins=complete transfers=4 remote=3 backing=restored\nAluminOS: X86-WAKE PASS iterations=1000000 lost=0 idle=hlt-ipi deadline=tsc-deadline\n";serial
    }
    #[test]
    fn every_home_must_join_and_receive_its_exact_share_with_real_timer_and_ipi(){
        let serial=serial();validate_x86_scheduler(&serial).unwrap();
        for (from,to) in [("receipts=250000","receipts=249999"),("timer-irqs=1","timer-irqs=0"),("hlt-ipi=9","hlt-ipi=0"),("ipi-irqs=10","ipi-irqs=0"),("transfers=4","transfers=3"),("lost=0","lost=1"),("wrong-cpu=rejected","wrong-cpu=accepted"),("depth=0","depth=1"),("backing=restored","backing=retained"),("idle=hlt-ipi","idle=spin")]{assert!(validate_x86_scheduler(&serial.replace(from,to)).is_err(),"{from}");}
        for row in serial.lines().filter(|line|line.contains("X86-SCHED")||line.contains("X86-WAKE")||line.contains("X86-MASK")){
            assert!(validate_x86_scheduler(&serial.replace(&format!("{row}\n"),"")).is_err());
            assert!(validate_x86_scheduler(&(serial.clone()+row+"\n")).is_err());
        }
    }
}


/// Additional SMP proof over the unchanged preserved Browser interaction/HTTPS
/// classifier. A successful one-CPU closure cannot supply these records.
pub fn validate_x86_browser(serial:&str)->Result<(),String>{
    validate_x86_cpus(serial)?;
    for marker in ["AluminOS: SMP BEGIN cpus=4","AluminOS: SMP-HOST STARTED cpus=4 primary-runtime=retained mappings=shared roots=admitted",
        "AluminOS: SMP-RESPONSE-CONSOLE PASS owner=0 peer=2 contended=true headers=retained",
        "AluminOS: SMP-EXECUTOR NOTIFY source=2 owner=0 after-publication=true wake=ipi"]{
        if serial.lines().filter(|line|*line==marker).count()!=1{return Err(format!("missing/duplicate preserved SMP evidence: {marker}"));}
    }
    let joined=serial.lines().position(|line|line.starts_with("AluminOS: SMP-PTHREAD-PROBE PASS ")).ok_or("missing joined fixture")?;
    let panic=serial.lines().position(|line|line.starts_with("AluminOS: SMP-WORKER-PANIC PASS ")).ok_or("missing panic completion")?;
    let mut fixture_homes=Vec::new();let mut ids=std::collections::BTreeSet::new();let mut fixture_tcbs=std::collections::BTreeSet::new();let mut browser_workers=0;
    for (position,line) in serial.lines().enumerate().filter(|(_,line)|line.starts_with("AluminOS: SMP-PTHREAD ENTRY ")){
        let f:Vec<_>=line.split_whitespace().collect();if f.len()!=8||f[7]!="tls=validated"||!matches!(f[3],"phase=fixture"|"phase=browser"){return Err("invalid actual pthread entry".into());}
        let number=|field:&str,prefix:&str|->Result<u64,String>{field.strip_prefix(prefix).ok_or("missing pthread field")?.parse().map_err(|_|"invalid pthread number".into())};
        let home=number(f[4],"home=")?;let id=number(f[5],"id=")?;
        let tcb=u64::from_str_radix(f[6].strip_prefix("tcb=0x").ok_or("missing actual TCB")?,16).map_err(|_|"invalid TCB")?;
        if !(1..=3).contains(&home)||id==0||tcb==0||!ids.insert(id){return Err("foreign home or duplicate pthread identity/TLS".into());}
        if (f[3]=="phase=fixture" && position>=joined)||(f[3]=="phase=browser" && (position<=joined||position<=panic)){return Err("pthread entry crossed its joined phase".into());}
        if f[3]=="phase=fixture" {if !fixture_tcbs.insert(tcb){return Err("duplicate live fixture TLS".into());}fixture_homes.push(home);} else {browser_workers+=1;}
    }
    // Accept both legacy all-AP fixture [1,1,2,3] and web_home-reserved [1,1,2,2].
    fixture_homes.sort_unstable();
    let (expected_homes, expected_peer) = match fixture_homes.as_slice() {
        [1, 1, 2, 3] => ("1,2,3,1", "3"),
        [1, 1, 2, 2] => ("1,2,1,2", "1"),
        _ => return Err("missing all-AP pthread fixture or preserved Browser worker".into()),
    };
    if browser_workers==0{return Err("missing all-AP pthread fixture or preserved Browser worker".into());}
    let panic_marker = format!("AluminOS: SMP-WORKER-PANIC PASS home=2 caught=1 drops=1 peer={expected_peer}-progress terminal=returned-to-pthread joins=4");
    if serial.lines().filter(|line|*line==panic_marker).count()!=1{return Err(format!("missing/duplicate preserved SMP evidence: {panic_marker}"));}
    let probe:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: SMP-PTHREAD-PROBE ")).collect();
    if probe.len()!=1{return Err("missing or duplicate public pthread fixture".into());}
    let probe_prefix = format!("AluminOS: SMP-PTHREAD-PROBE PASS owner=0 children=4 homes={expected_homes} tls=isolated mutex-turns=1024 condition-waits=");
    let count=probe[0].strip_prefix(&probe_prefix).and_then(|s|s.strip_suffix(" joins=4")).and_then(|s|s.parse::<u64>().ok());
    if count.is_none_or(|v|v==0){return Err("incomplete mlibc mutex/condition/join fixture".into());}Ok(())
}

#[cfg(test)]
mod preserved_smp_tests{
    use super::*;
    #[test]
    fn browser_requires_actual_worker_entry_tls_panic_join_and_remote_executor_notify(){
        let mut s="AluminOS: SMP BEGIN cpus=4\nAluminOS: SMP-HOST STARTED cpus=4 primary-runtime=retained mappings=shared roots=admitted\n".to_owned();
        for cpu in 0..4{s+=&format!("AluminOS: X86-SMP CPU id={cpu} apic={cpu} timer=2 ipi=3 mode=xapic irq-stack=private\n");}
        for (index,home) in [1,2,3,1].into_iter().enumerate(){let id=index+1;s+=&format!("AluminOS: SMP-PTHREAD ENTRY phase=fixture home={home} id={id} tcb=0x{id}000 tls=validated\n");}
        s+="AluminOS: SMP-PTHREAD-PROBE PASS owner=0 children=4 homes=1,2,3,1 tls=isolated mutex-turns=1024 condition-waits=30 joins=4\nAluminOS: SMP-WORKER-PANIC PASS home=2 caught=1 drops=1 peer=3-progress terminal=returned-to-pthread joins=4\nAluminOS: SMP-PTHREAD ENTRY phase=browser home=2 id=5 tcb=0x1000 tls=validated\nAluminOS: SMP-EXECUTOR NOTIFY source=2 owner=0 after-publication=true wake=ipi\n";
        s+="AluminOS: SMP-RESPONSE-CONSOLE PASS owner=0 peer=2 contended=true headers=retained\n";
        validate_x86_browser(&s).unwrap();
        let reserved = s
            .replace("home=3 id=3", "home=1 id=3")
            .replace("home=1 id=4", "home=2 id=4")
            .replace("homes=1,2,3,1", "homes=1,2,1,2")
            .replace("peer=3-progress", "peer=1-progress");
        validate_x86_browser(&reserved).unwrap();
        for (old,new) in [("home=3 id=3","home=2 id=3"),("tcb=0x3000","tcb=0x2000"),("source=2","source=0"),("joins=4","joins=1"),("tls=validated","tls=unknown"),("timer=2","timer=0"),("condition-waits=30","condition-waits=0"),("phase=browser","phase=fixture")]{assert!(validate_x86_browser(&s.replace(old,new)).is_err(),"{old}");}
        for row in s.lines(){assert!(validate_x86_browser(&s.replace(&format!("{row}\n"),"")).is_err(),"{row}");}
    }
}

/// Require reservation geometry and retirement evidence in the native x86 run.
pub fn validate_x86_reservation(serial: &str) -> Result<(), String> {
    let expected = "AluminOS: SMP-RESERVATION PASS rounds=16 bytes=34359738368 alignment=34359738368 committed=8192 guards=vacant retired=all-cpus";
    let actual: Vec<_> = serial.lines().filter(|s| s.starts_with("AluminOS: SMP-RESERVATION ")).collect();
    if actual != [expected] { return Err("missing or inconsistent x86 reservation evidence".into()); }
    let decommit="AluminOS: SMP-DECOMMIT PASS rounds=16 partial=4096 neighbor=preserved faults=all-cpus recommit=zero";
    let actual: Vec<_> = serial.lines().filter(|s| s.starts_with("AluminOS: SMP-DECOMMIT ")).collect();
    if actual != [decommit] { return Err("missing or inconsistent partial decommit evidence".into()); }
    Ok(())
}
#[cfg(test)]
mod reservation_tests {
    #[test]
    fn rejects_absent_duplicate_or_partial_reservation_evidence() {
        let valid = "AluminOS: SMP-RESERVATION PASS rounds=16 bytes=34359738368 alignment=34359738368 committed=8192 guards=vacant retired=all-cpus\nAluminOS: SMP-DECOMMIT PASS rounds=16 partial=4096 neighbor=preserved faults=all-cpus recommit=zero";
        assert!(super::validate_x86_reservation(valid).is_ok());
        for bad in [String::new(), format!("{valid}\n{valid}"), valid.replace("rounds=16", "rounds=15"), valid.replace("all-cpus", "owner")] {
            assert!(super::validate_x86_reservation(&bad).is_err());
        }
    }
}
