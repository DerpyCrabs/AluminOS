//! Architecture-specific host integration of the production interrupt backend.
use aluminos_platform::Error;
#[path = "interrupt.rs"]
pub mod interrupt;
#[path = "time.rs"]
mod time;
#[test]
fn x86_routes_have_physical_destination_and_no_delivery_flags() {
    use aluminos_platform::{MsiMessage, Polarity, Trigger};
    assert_eq!(
        interrupt::msi_message(0x37, 0xa0),
        Ok(MsiMessage {
            address: 0xfee37000,
            data: 0xa0
        })
    );
    for v in [0, 31, 255] {
        assert_eq!(
            interrupt::msi_message(0, v),
            Err(Error::InvalidInterrupt)
        );
    }
    assert_eq!(
        interrupt::ioapic_redirection(41, Trigger::Level, Polarity::Low, true),
        0x1a029
    );
    assert_eq!(
        interrupt::ioapic_redirection(41, Trigger::Edge, Polarity::High, false),
        41
    );
}
#[test]
fn frequency_requires_all_cpuid15_operands() {
    assert_eq!(
        time::cpuid_frequency(1, 1, 1_000_000_000),
        Ok(1_000_000_000)
    );
    assert_eq!(
        time::cpuid_frequency(2, 250, 24_000_000),
        Ok(3_000_000_000)
    );
    for (d, n, c) in [(0, 1, 1), (1, 0, 1), (1, 1, 0), (3, 1, 1)] {
        assert_eq!(time::cpuid_frequency(d, n, c), Err(Error::Unsupported));
    }
}

#[test]
fn kvm_frequency_requires_the_real_vendor_and_advertised_leaf() {
    let vendor = [0x4b4d564b, 0x564b4d56, 0x0000004d];
    assert_eq!(time::kvm_cpuid_frequency(vendor, 0x40000010, 3_417_600), Ok(3_417_600_000));
    assert_eq!(time::kvm_cpuid_frequency(vendor, 0x40000010, u32::MAX), Ok(u64::from(u32::MAX)*1000));
    for highest in [0, 0x40000001, 0x4000000f, 0x40000100, u32::MAX] {
        assert_eq!(time::kvm_cpuid_frequency(vendor, highest, 1), Err(Error::Unsupported));
    }
    assert_eq!(time::kvm_cpuid_frequency(vendor, 0x40000010, 0), Err(Error::Unsupported));
    for field in 0..3 {
        let mut wrong=vendor;wrong[field]^=1;
        assert_eq!(time::kvm_cpuid_frequency(wrong, 0x40000010, 1), Err(Error::Unsupported));
    }
}

