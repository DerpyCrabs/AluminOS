#!/usr/bin/env python3
"""Install proposed admission APIs ONLY in the disposable Spark3 source copy."""
import difflib, pathlib, socket
root = pathlib.Path(__file__).resolve().parents[2]
assert socket.gethostname() == 'spark-acb5'
assert str(root).startswith('/tmp/aluminos-input-adapter-')
changes = {}
p = root/'kernel/src/pci_device.rs'
s = p.read_text(); before = s
assert 'fn admit_bus_master(' not in s, 'fixture already applied'
needle = '#[cfg(not(test))]\npub use native'
helper = '''/// Polling-only enable transaction. Caller authenticates Domain and claim,
/// checks DMA translation state, and quarantines on every mutation failure.
pub(crate) fn admit_bus_master(c: &mut impl Configuration) -> Result<()> {
    let command = c.read(4, true)?;
    if command & 7 != 2 { return Err(HostError::Denied); }
    if c.read(6, true)? & 0x10 != 0 {
        let mut next = (c.read(0x34, false)? & 255) as usize;
        let mut seen = [false; 256];
        while next != 0 {
            if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
                return Err(HostError::Invalid);
            }
            seen[next] = true;
            let header = c.read(next, false)?;
            let kind = header & 255;
            let control = header >> 16;
            if (kind == 5 && control & 1 != 0)
                || (kind == 0x11 && control & 0x8000 != 0) { return Err(HostError::Denied); }
            next = ((header >> 8) & 255) as usize;
        }
    }
    // BME and INTx Disable, retaining memory decode. No numeric config API.
    checked_write(c, 4, true, command | 0x404)
}

'''
assert needle in s
s=s.replace(needle, helper+needle)
needle='        pub fn dma_preflight(&self) -> Result<()> {'
methods='''        pub(crate) fn belongs_to(&self, host: &BootstrapHost) -> bool {
            core::ptr::eq(self.host, host)
        }
        pub(crate) fn enable_bus_master(&self, domain: &crate::dma::Domain<'_, '_>) -> Result<()> {
            if !domain.belongs_to(self) { return Err(HostError::Denied); }
            self.host.device_enable_bus_master(&self.id)
        }
'''
assert needle in s
s=s.replace(needle,methods+needle)
p.write_text(s); changes[p.relative_to(root)]=(before,s)
p=root/'kernel/src/acpi_host.rs'; s=p.read_text(); before=s
needle='        pub(crate) fn device_enable_memory(&self, token: &FunctionToken) -> Result<()> {'
method='''        pub(crate) fn device_enable_bus_master(&self, token: &FunctionToken) -> Result<()> {
            self.with(|s| {
                use crate::pci_device::Configuration;
                let id = token.0;
                let mut c = s.device_config(id)?;
                dma_off(&mut c)?;
                let d = s.devices.get(id)?;
                if d.bars.iter().flatten().any(|b| b.lease.is_none())
                    || d.borrowed_bars == 0 { return Err(HostError::Denied); }
                let command = c.read(4, true)?;
                let result = crate::pci_device::admit_bus_master(&mut c);
                if result.is_err() {
                    s.devices.get_mut(id)?.healthy = false;
                    crate::pci_device::quarantine_decode(&mut c, command, &mut s.poisoned);
                }
                result
            })
        }
'''
assert needle in s
s=s.replace(needle,method+needle);p.write_text(s);changes[p.relative_to(root)]=(before,s)
out=root/'tests/input-device/evidence'
out.mkdir(exist_ok=True)
(out/'admission-fixture.patch').write_text(''.join(''.join(difflib.unified_diff(a.splitlines(True),b.splitlines(True),fromfile='a/'+str(p),tofile='b/'+str(p))) for p,(a,b) in changes.items()))
# Isolated native build hooks; parent owns actual kernel wiring/manifests.
p=root/'kernel/src/main.rs';s=p.read_text()
if 'mod input_device;' not in s: s=s.replace('mod pci_device;', 'mod pci_device;\nmod input_device;')
# Force real code generation and ELF retention for the complete initialize and
# InputSource paths without running them or fabricating their authority inputs.
s+='''
#[used]
static INPUT_ADAPTER_LINK: fn(&'static acpi_host::BootstrapHost, pci_device::Device<'static>, &'static frame_owner::Frames, &'static aluminos_acpi::pci::Interpreter<'static>, &boot_launch::Verified) -> Result<input_device::NativeInput, aluminos_virtio::Error> = input_device::initialize;
#[used]
static INPUT_ADAPTER_POLL_LINK: fn(&mut input_device::NativeInput, usize, &mut dyn aluminos_input::InputSink) -> Result<usize, aluminos_input::Error> = <input_device::NativeInput as aluminos_input::InputSource>::poll;
#[used]
static INPUT_ADAPTER_LED_LINK: fn(&mut input_device::NativeInput, aluminos_input::Led, bool) -> Result<(), aluminos_input::Error> = <input_device::NativeInput as aluminos_input::InputSource>::set_led;
'''
p.write_text(s)
p=root/'kernel/Cargo.toml';s=p.read_text()
for name in ['input','virtio']:
    if 'aluminos-'+name not in s: s+='\naluminos-'+name+' = { path = "../drivers/'+name+'" }\n'
p.write_text(s)

# Expose focused host targets only in this disposable workspace.
p=root/'tests/architecture/Cargo.toml';s=p.read_text()
if 'aluminos-virtio' not in s:
    s=s.replace('[dev-dependencies]', '[dev-dependencies]\naluminos-virtio = { path = "../../drivers/virtio" }')
for name,path in [('input_adapter','queue_adapter.rs'),('input_admission','admission.rs')]:
    if 'name = "'+name+'"' not in s:
        s+='\n[[test]]\nname = "'+name+'"\npath = "../input-device/'+path+'"\n'
p.write_text(s)
