use crate::Arch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    Capacity,
    MalformedTable,
    WriteText,
    WriteRodata,
    ExecuteData,
    RetiredAlias,
}
impl Probe {
    #[cfg(test)]
    const POST: [Self; 4] = [
        Self::WriteText,
        Self::WriteRodata,
        Self::ExecuteData,
        Self::RetiredAlias,
    ];
    pub const fn id(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::MalformedTable => "malformed-table",
            Self::WriteText => "write-text",
            Self::WriteRodata => "write-rodata",
            Self::ExecuteData => "execute-data",
            Self::RetiredAlias => "retired-alias",
        }
    }
    pub const fn phase(self) -> &'static str {
        match self {
            Self::Capacity | Self::MalformedTable => "pre",
            _ => "post",
        }
    }
}
/// Verify the diagnostic in a continuing system boot. The normal runner owns
/// browser interaction, clean shutdown and persistent-root validation.
pub fn verify_runtime(arch: Arch, requested: &str, serial: &str) -> Result<(), String> {
    use Probe::*;
    let all = [
        Capacity,
        MalformedTable,
        WriteText,
        WriteRodata,
        ExecuteData,
        RetiredAlias,
    ];
    let cases = if requested == "memory-post" {
        &all[2..]
    } else {
        std::slice::from_ref(
            all.iter()
                .find(|case| case.id() == requested)
                .ok_or("unknown memory diagnostic")?,
        )
    };
    let mut records = serial
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("MEMORY-PROBE"));
    let takeover = serial
        .lines()
        .position(|line| line.starts_with("AluminOS: OWNED-MEMORY "))
        .ok_or("missing takeover")?;
    let reread = serial
        .lines()
        .position(|line| line == "AluminOS: ACPI reread checksum=ok")
        .ok_or("missing ACPI reread")?;
    if takeover >= reread {
        return Err("invalid takeover order".into());
    }
    for &case in cases {
        let prefix = format!(
            "AluminOS: MEMORY-PROBE v=1 case={} arch={} phase={} event=",
            case.id(),
            arch.name(),
            case.phase()
        );
        let (first, begin) = records.next().ok_or("missing probe begin")?;
        let (_, evidence) = records.next().ok_or("missing probe evidence")?;
        let (last, pass) = records.next().ok_or("missing probe result")?;
        if begin != format!("{prefix}begin") || pass != format!("{prefix}pass") {
            return Err("wrong probe identity or result".into());
        }
        let evidence = evidence
            .strip_prefix(&prefix)
            .ok_or("wrong evidence identity")?;
        if case.phase() == "pre" {
            if last >= takeover {
                return Err("rejection after takeover".into());
            }
            verify_rejection(arch, case, evidence)?;
        } else {
            if first <= reread {
                return Err("fault before verified takeover".into());
            }
            verify_fault(arch, case, evidence)?;
        }
    }
    if records.next().is_some() {
        return Err("unexpected extra memory probe".into());
    }
    Ok(())
}

fn fields<'a>(text: &'a str, keys: &[&str]) -> Result<Vec<&'a str>, String> {
    let tokens: Vec<_> = text.split(' ').collect();
    if tokens.len() != keys.len() {
        return Err("wrong evidence field count".into());
    }
    tokens
        .iter()
        .zip(keys)
        .map(|(token, key)| {
            token
                .strip_prefix(&format!("{key}="))
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("expected field {key}"))
        })
        .collect()
}
fn hex(text: &str) -> Result<u64, String> {
    let digits = text.strip_prefix("0x").ok_or("hex requires 0x")?;
    if digits.len() != 16
        || !digits
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("hex requires sixteen lowercase digits".into());
    }
    u64::from_str_radix(digits, 16).map_err(|e| e.to_string())
}
fn decimal(text: &str) -> Result<u64, String> {
    if text.is_empty()
        || !text.bytes().all(|b| b.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return Err("noncanonical decimal".into());
    }
    text.parse::<u64>().map_err(|e| e.to_string())
}
fn verify_rejection(arch: Arch, case: Probe, evidence: &str) -> Result<(), String> {
    let values = fields(
        evidence.strip_prefix("reject ").ok_or("expected reject")?,
        &[
            "stage",
            "error",
            "root0-before",
            "root1-before",
            "root0-after",
            "root1-after",
            "activation-calls",
            "injection-count",
        ],
    )?;
    let expected = match case {
        Probe::Capacity => ("build", "capacity"),
        Probe::MalformedTable => ("verify", "descriptor"),
        _ => return Err("wrong rejection phase".into()),
    };
    let roots = values[2..6]
        .iter()
        .map(|v| hex(v))
        .collect::<Result<Vec<_>, _>>()?;
    if (values[0], values[1]) != expected
        || roots[0] != roots[2]
        || roots[1] != roots[3]
        || (arch == Arch::X86_64 && roots[1] != 0)
        || values[6] != "0"
        || values[7] != "1"
    {
        return Err("rejection did not prove exact error and unchanged inactive roots".into());
    }
    Ok(())
}

fn verify_fault(arch: Arch, case: Probe, evidence: &str) -> Result<(), String> {
    let values = fields(
        evidence.strip_prefix("fault ").ok_or("expected fault")?,
        &[
            "vector",
            "pc",
            "address",
            "status",
            "expected-pc",
            "expected-address",
            "expected-status",
            "status-mask",
            "fault-count",
            "restored",
        ],
    )?;
    let vector = decimal(values[0])?;
    let frame = values[1..8]
        .iter()
        .map(|value| hex(value))
        .collect::<Result<Vec<_>, _>>()?;
    let (pc, address, status, expected_pc, expected_address, expected_status, mask) = (
        frame[0], frame[1], frame[2], frame[3], frame[4], frame[5], frame[6],
    );
    // The guest cannot select its own acceptance mask. Only ARM data aborts
    // allow optional instruction-syndrome bits; instruction aborts check all bits.
    let (required_vector, required_status, required_mask) = match arch {
        Arch::Aarch64 => (
            512,
            match case {
                Probe::WriteText | Probe::WriteRodata => 0x9600004f,
                Probe::ExecuteData => 0x8600000f,
                Probe::RetiredAlias => 0x96000006,
                _ => return Err("wrong fault phase".into()),
            },
            if case == Probe::ExecuteData {
                u64::MAX
            } else {
                0xffff_ffff_fe00_07ff
            },
        ),
        Arch::X86_64 => (
            14,
            match case {
                Probe::WriteText | Probe::WriteRodata => 3,
                Probe::ExecuteData => 17,
                Probe::RetiredAlias => 0,
                _ => return Err("wrong fault phase".into()),
            },
            u64::MAX,
        ),
    };
    // Current-EL synchronous exceptions can arrive from SP0 or SPx on ARM.
    // Lower-EL and asynchronous vector slots remain invalid for these probes.
    let vector_matches = vector == required_vector || (arch == Arch::Aarch64 && vector == 0);
    if !vector_matches
        || mask != required_mask
        || expected_status != required_status
        || status & mask != required_status
        || pc != expected_pc
        || address != expected_address
        || values[8] != "1"
        || values[9] != "1"
    {
        return Err("fault violates fixed architecture predicate, frame or restoration".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefix(arch: Arch, case: Probe) -> String {
        format!(
            "AluminOS: MEMORY-PROBE v=1 case={} arch={} phase={}",
            case.id(),
            arch.name(),
            case.phase()
        )
    }
    fn pre(arch: Arch, case: Probe) -> String {
        let p = prefix(arch, case);
        let (stage, error) = match case {
            Probe::Capacity => ("build", "capacity"),
            Probe::MalformedTable => ("verify", "descriptor"),
            _ => panic!("pre fixture only"),
        };
        format!(
            "AluminOS: BOOT-STATE end support=unvalidated\nAluminOS: ABI stack aligned=true\n{p} event=begin\n{p} event=reject stage={stage} error={error} root0-before=0x0000000000001000 root1-before=0x0000000000000000 root0-after=0x0000000000001000 root1-after=0x0000000000000000 activation-calls=0 injection-count=1\n{p} event=pass\nAluminOS: TEST PASS\n"
        )
    }
    #[test]
    fn runtime_probes_confirm_takeover_order_and_reject_spliced_records() {
        for arch in [Arch::X86_64, Arch::Aarch64] {
            let boot = "AluminOS: OWNED-MEMORY roots=1 tables=8 leaves=4096 page-size=4096\nAluminOS: ACPI reread checksum=ok\n";
            for case in [Probe::Capacity, Probe::MalformedTable] {
                let serial = pre(arch, case);
                assert!(verify_runtime(arch, case.id(), &format!("{serial}{boot}")).is_ok());
                assert!(verify_runtime(arch, case.id(), &format!("{boot}{serial}")).is_err());
            }
            for case in Probe::POST {
                let serial = post(arch, case);
                assert!(verify_runtime(arch, case.id(), &serial).is_ok());
                assert!(verify_runtime(
                    arch,
                    case.id(),
                    &serial.replace("fault-count=1", "fault-count=0")
                )
                .is_err());
            }
        }
    }

    // Independent fixture literals: ARM's architecture host tests and x86's
    // architectural supervisor #PF codes. Do not derive these from the parser.
    fn fixture_status(arch: Arch, case: Probe) -> (u64, u64, u64) {
        match (arch, case) {
            (Arch::Aarch64, Probe::WriteText | Probe::WriteRodata) => {
                (512, 0x9600004f, 0xfffffffffe0007ff)
            }
            (Arch::Aarch64, Probe::ExecuteData) => (512, 0x8600000f, u64::MAX),
            (Arch::Aarch64, Probe::RetiredAlias) => (512, 0x96000006, 0xfffffffffe0007ff),
            (Arch::X86_64, Probe::WriteText | Probe::WriteRodata) => (14, 3, u64::MAX),
            (Arch::X86_64, Probe::ExecuteData) => (14, 17, u64::MAX),
            (Arch::X86_64, Probe::RetiredAlias) => (14, 0, u64::MAX),
            _ => panic!("post fixture only"),
        }
    }
    fn post(arch: Arch, case: Probe) -> String {
        let p = prefix(arch, case);
        let (vector, status, mask) = fixture_status(arch, case);
        let roots = if arch == Arch::Aarch64 { 2 } else { 1 };
        format!(
            "AluminOS: BOOT-STATE end support=unvalidated\nAluminOS: ABI stack aligned=true\nAluminOS: OWNED-MEMORY roots={roots} tables=4 leaves=10 page-size=4096\nAluminOS: ACPI reread checksum=ok\n{p} event=begin\n{p} event=fault vector={vector} pc=0xffff800000001000 address=0xffff800000002000 status={status:#018x} expected-pc=0xffff800000001000 expected-address=0xffff800000002000 expected-status={status:#018x} status-mask={mask:#018x} fault-count=1 restored=1\n{p} event=pass\nAluminOS: TEST PASS\n"
        )
    }
    #[test]
    fn grouped_faults_require_order_and_restoration() {
        for arch in [Arch::Aarch64, Arch::X86_64] {
            let mut serial =
                String::from("AluminOS: OWNED-MEMORY roots=1\nAluminOS: ACPI reread checksum=ok\n");
            for probe in Probe::POST {
                for line in post(arch, probe)
                    .lines()
                    .filter(|l| l.contains("MEMORY-PROBE"))
                {
                    serial.push_str(line);
                    serial.push('\n');
                }
            }
            verify_runtime(arch, "memory-post", &serial).unwrap();
            for changed in [
                serial.replace("restored=1", "restored=0"),
                serial.replace("case=write-rodata", "case=write-text"),
                serial.replace(
                    "expected-address=0xffff800000002000",
                    "expected-address=0xffff800000003000",
                ),
                format!("{serial}AluminOS: MEMORY-PROBE unexpected\n"),
            ] {
                assert!(verify_runtime(arch, "memory-post", &changed).is_err());
            }
        }
    }
}
