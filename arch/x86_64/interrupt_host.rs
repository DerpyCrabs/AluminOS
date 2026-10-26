//! Architecture-specific host integration of the production interrupt backend.
use aluminos_platform::Error;
#[path = "interrupt.rs"]
mod interrupt;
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

