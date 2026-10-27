#!/usr/bin/env python3
"""Compile-only integration hooks in the isolated Spark2 tree, never a guest."""
import difflib
from pathlib import Path
import socket
root = Path(__file__).resolve().parents[2]
assert socket.gethostname() == 'spark-a862'
assert str(root) == '/home/crab/Projects/AluminOS-runs/net-adapter-0046/source'
changes = {}
p=root/'kernel/src/main.rs'; s=p.read_text(); before=s
for module in ['virtio_device','net_device']:
    if f'mod {module};' not in s:
        s=s.replace('mod input_device;', f'mod input_device;\nmod {module};')
s+='''
// Compile fixture: retain real monomorphized paths without invoking them.
#[used]
static NATIVE_NET_INIT: fn(&'static acpi_host::BootstrapHost, pci_device::Device<'static>, &'static frame_owner::Frames, &'static aluminos_acpi::pci::Interpreter<'static>, &boot_launch::Verified) -> Result<net_device::NativeNet, aluminos_virtio::Error> = net_device::initialize;
#[used]
static NATIVE_NET_POLL: fn(&mut net_device::NativeNet, usize, &mut dyn aluminos_net::FrameSink) -> Result<usize, aluminos_net::Error> = <net_device::NativeNet as aluminos_net::NetworkDevice>::poll;
#[used]
static NATIVE_NET_TX: fn(&mut net_device::NativeNet, aluminos_net::FrameRef<'_>) -> Result<(), aluminos_net::Error> = <net_device::NativeNet as aluminos_net::NetworkDevice>::transmit;
#[used]
static NATIVE_NET_MAC: fn(&net_device::NativeNet) -> aluminos_net::MacAddress = <net_device::NativeNet as aluminos_net::NetworkDevice>::mac_address;
#[used]
static NATIVE_INPUT_INIT: fn(&'static acpi_host::BootstrapHost, pci_device::Device<'static>, &'static frame_owner::Frames, &'static aluminos_acpi::pci::Interpreter<'static>, &boot_launch::Verified) -> Result<input_device::NativeInput, aluminos_virtio::Error> = input_device::initialize;
#[used]
static NATIVE_INPUT_POLL: fn(&mut input_device::NativeInput, usize, &mut dyn aluminos_input::InputSink) -> Result<usize, aluminos_input::Error> = <input_device::NativeInput as aluminos_input::InputSource>::poll;
#[used]
static NATIVE_INPUT_LED: fn(&mut input_device::NativeInput, aluminos_input::Led, bool) -> Result<(), aluminos_input::Error> = <input_device::NativeInput as aluminos_input::InputSource>::set_led;
#[used]
static NETWORK_HANDOFF: for<'h> fn(&'h acpi_host::BootstrapHost, &aluminos_acpi::pci::PciRoot, &pci_guest::Inventory<'h>, usize, &boot_launch::VerifiedNetworkHandoff, &mut pci_device::ClaimStage) -> Result<pci_device::Device<'h>, aluminos_acpi::host::HostError> = input_handoff::claim_network;
'''
p.write_text(s);changes[p.relative_to(root)]=(before,s)
p=root/'kernel/Cargo.toml';s=p.read_text();before=s
if 'aluminos-net =' not in s:s+='\naluminos-net = { path = "../drivers/net" }\n'
p.write_text(s);changes[p.relative_to(root)]=(before,s)
p=root/'tests/architecture/Cargo.toml';s=p.read_text();before=s
for name,path in [('net_handoff','../net-device/handoff.rs'),('net_packet_adapter','../net-device/packet_adapter.rs'),('pci_transaction','src/pci_device_tests.rs')]:
    if f'name = "{name}"' not in s:s+=f'\n[[test]]\nname = "{name}"\npath = "{path}"\n'
p.write_text(s);changes[p.relative_to(root)]=(before,s)
(root.parent/'compile-fixture.patch').write_text(''.join(''.join(difflib.unified_diff(a.splitlines(True),b.splitlines(True),fromfile='a/'+str(p),tofile='b/'+str(p))) for p,(a,b) in changes.items()))
