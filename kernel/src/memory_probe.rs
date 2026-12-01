//! Safe vocabulary for finite boot-memory acceptance experiments.
//! Hardware authority and evidence constructors remain architecture-local.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Capacity,
    MalformedTable,
    WriteText,
    WriteRodata,
    ExecuteData,
    RetiredAlias,
}
impl Case {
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
    pub const fn phase(self) -> Phase {
        match self {
            Self::Capacity | Self::MalformedTable => Phase::Pre,
            _ => Phase::Post,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Pre,
    Post,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreCase {
    Capacity,
    MalformedTable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostCase {
    WriteText,
    WriteRodata,
    ExecuteData,
    RetiredAlias,
}
impl PreCase {
    pub const fn id(self) -> Case {
        match self { Self::Capacity => Case::Capacity, Self::MalformedTable => Case::MalformedTable }
    }
}
impl PostCase {
    pub const fn id(self) -> Case {
        match self {
            Self::WriteText => Case::WriteText, Self::WriteRodata => Case::WriteRodata,
            Self::ExecuteData => Case::ExecuteData, Self::RetiredAlias => Case::RetiredAlias,
        }
    }
}
/// Each finite post-activation probe can consume its authority only once.
/// Architecture owners still verify roots and exception-state restoration per call.
#[derive(Default)]
pub struct ProbeSet(u8);
impl ProbeSet {
    pub const fn new() -> Self { Self(0) }
    pub fn claim(&mut self, case: PostCase) -> Result<(), ProbeError> {
        let bit = 1 << case as u8;
        if self.0 & bit != 0 { return Err(ProbeError::RepeatedFault); }
        self.0 |= bit;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectStage {
    Build,
    Verify,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectError {
    Capacity,
    Descriptor,
}
pub struct RejectionRecord {
    pub case: Case,
    pub stage: RejectStage,
    pub error: RejectError,
    pub root0_before: u64,
    pub root1_before: u64,
    pub root0_after: u64,
    pub root1_after: u64,
    pub activation_calls: u32,
    pub injection_count: u32,
}
pub struct FaultRecord {
    pub case: Case,
    pub vector: u32,
    pub pc: u64,
    pub address: u64,
    pub status: u64,
    pub expected_pc: u64,
    pub expected_address: u64,
    pub expected_status: u64,
    pub status_mask: u64,
    pub fault_count: u32,
    pub restored: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeError {
    Setup,
    WrongError,
    Injection,
    UnexpectedSuccess,
    UnexpectedFault,
    NoFault,
    RepeatedFault,
    Restore(Option<[u64; 3]>),
    StateChanged,
}

impl Phase {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Pre => "pre",
            Self::Post => "post",
        }
    }
}
impl ProbeError {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::WrongError => "wrong-error",
            Self::Injection => "injection",
            Self::UnexpectedSuccess => "unexpected-success",
            Self::UnexpectedFault => "unexpected-fault",
            Self::NoFault => "no-fault",
            Self::RepeatedFault => "repeated-fault",
            Self::Restore(_) => "restore",
            Self::StateChanged => "state-changed",
        }
    }
}
fn prefix(w: &mut impl core::fmt::Write, arch: &str, case: Case) -> core::fmt::Result {
    write!(
        w,
        "AluminOS: MEMORY-PROBE v=1 case={} arch={} phase={}",
        case.id(),
        arch,
        case.phase().id()
    )
}
pub fn begin(w: &mut impl core::fmt::Write, arch: &str, case: Case) -> core::fmt::Result {
    prefix(w, arch, case)?;
    writeln!(w, " event=begin")
}
pub fn passed(w: &mut impl core::fmt::Write, arch: &str, case: Case) -> core::fmt::Result {
    prefix(w, arch, case)?;
    writeln!(w, " event=pass")
}
pub fn failed(
    w: &mut impl core::fmt::Write,
    arch: &str,
    case: Case,
    error: ProbeError,
) -> core::fmt::Result {
    prefix(w, arch, case)?;
    write!(w, " event=fail reason={}", error.id())?;
    if let ProbeError::Restore(Some([stage, expected, actual])) = error {
        write!(w, " stage={stage} expected={expected:#x} actual={actual:#x}")?;
    }
    writeln!(w)
}
pub fn rejection(
    w: &mut impl core::fmt::Write,
    arch: &str,
    r: &RejectionRecord,
) -> core::fmt::Result {
    prefix(w, arch, r.case)?;
    let stage = match r.stage {
        RejectStage::Build => "build",
        RejectStage::Verify => "verify",
    };
    let error = match r.error {
        RejectError::Capacity => "capacity",
        RejectError::Descriptor => "descriptor",
    };
    writeln!(
        w,
        " event=reject stage={stage} error={error} root0-before={:#018x} root1-before={:#018x} root0-after={:#018x} root1-after={:#018x} activation-calls={} injection-count={}",
        r.root0_before,
        r.root1_before,
        r.root0_after,
        r.root1_after,
        r.activation_calls,
        r.injection_count
    )
}
pub fn fault(w: &mut impl core::fmt::Write, arch: &str, r: &FaultRecord) -> core::fmt::Result {
    prefix(w, arch, r.case)?;
    writeln!(
        w,
        " event=fault vector={} pc={:#018x} address={:#018x} status={:#018x} expected-pc={:#018x} expected-address={:#018x} expected-status={:#018x} status-mask={:#018x} fault-count={} restored={}",
        r.vector,
        r.pc,
        r.address,
        r.status,
        r.expected_pc,
        r.expected_address,
        r.expected_status,
        r.status_mask,
        r.fault_count,
        u8::from(r.restored)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_begin_and_outcome_records() {
        let mut out = String::new();
        begin(&mut out, "aarch64", Case::WriteText).unwrap();
        passed(&mut out, "aarch64", Case::WriteText).unwrap();
        failed(&mut out, "aarch64", Case::WriteText, ProbeError::NoFault).unwrap();
        assert_eq!(
            out,
            "AluminOS: MEMORY-PROBE v=1 case=write-text arch=aarch64 phase=post event=begin\nAluminOS: MEMORY-PROBE v=1 case=write-text arch=aarch64 phase=post event=pass\nAluminOS: MEMORY-PROBE v=1 case=write-text arch=aarch64 phase=post event=fail reason=no-fault\n"
        );
    }
    #[test]
    fn rejection_preserves_nonzero_counters_for_host_rejection() {
        let mut out = String::new();
        rejection(
            &mut out,
            "x86_64",
            &RejectionRecord {
                case: Case::MalformedTable,
                stage: RejectStage::Verify,
                error: RejectError::Descriptor,
                root0_before: 0x1000,
                root1_before: 0,
                root0_after: 0x2000,
                root1_after: 0,
                activation_calls: 1,
                injection_count: 2,
            },
        )
        .unwrap();
        assert_eq!(
            out,
            "AluminOS: MEMORY-PROBE v=1 case=malformed-table arch=x86_64 phase=pre event=reject stage=verify error=descriptor root0-before=0x0000000000001000 root1-before=0x0000000000000000 root0-after=0x0000000000002000 root1-after=0x0000000000000000 activation-calls=1 injection-count=2\n"
        );
    }
    #[test]
    fn fault_preserves_actual_and_expected_fields() {
        let mut out = String::new();
        fault(
            &mut out,
            "x86_64",
            &FaultRecord {
                case: Case::ExecuteData,
                vector: 14,
                pc: 0x1000,
                address: 0x2000,
                status: 0x11,
                expected_pc: 0x3000,
                expected_address: 0x4000,
                expected_status: 0x11,
                status_mask: 0x7f,
                fault_count: 2,
                restored: false,
            },
        )
        .unwrap();
        assert_eq!(
            out,
            "AluminOS: MEMORY-PROBE v=1 case=execute-data arch=x86_64 phase=post event=fault vector=14 pc=0x0000000000001000 address=0x0000000000002000 status=0x0000000000000011 expected-pc=0x0000000000003000 expected-address=0x0000000000004000 expected-status=0x0000000000000011 status-mask=0x000000000000007f fault-count=2 restored=0\n"
        );
    }
}

#[cfg(test)]
mod probe_set_tests {
    use super::*;
    #[test]
    fn distinct_cases_once_and_duplicates_rejected() {
        let mut probes = ProbeSet::new();
        for case in [PostCase::WriteText, PostCase::WriteRodata, PostCase::ExecuteData, PostCase::RetiredAlias] {
            assert_eq!(probes.claim(case), Ok(()));
            assert_eq!(probes.claim(case), Err(ProbeError::RepeatedFault));
        }
        assert_eq!(probes.claim(PostCase::WriteText), Err(ProbeError::RepeatedFault));
    }
}
