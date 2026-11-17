"""Host prerequisites for the native composite USB fixture.

Use through remote.sh usb-fixture-prepare. Preparation checks installed USB/IP modules without loading them. The probe
connects a local gadget to a local host controller through a private socket pair.
"""
import hashlib
import json
import platform
import os
from pathlib import Path
import subprocess
import sys
import time
import socket

KEYBOARD_REPORT = bytes.fromhex(
    '05010906a101050719e029e715002501750195088102950175088101'
    '9505750105081901290591029501750391019506750815002565'
    '0507190029658100c0')


def free_port(status):
    for line in status.splitlines()[1:]:
        fields = line.split()
        if len(fields) == 7 and fields[0] == 'hs' and fields[2] == '004':
            return int(fields[1])
    raise RuntimeError('No free high-speed USB/IP port')


class LocalUsbIp:
    """Connect kernel USB/IP peers without a listening network service."""
    def __init__(self, udc):
        self.udc = Path('/sys/devices/platform') / udc
        self.host = Path('/sys/devices/platform/vhci_hcd.0')
        self.sockets = []
        self.port = None
        self.exported = False

    def connect(self):
        port = free_port((self.host / 'status').read_text())
        self.sockets = list(socket.socketpair())
        (self.udc / 'usbip_sockfd').write_text(str(self.sockets[0].fileno()) + '\n')
        self.exported = True
        # USB_SPEED_HIGH=3; one point-to-point device, arbitrary nonzero devid.
        (self.host / 'attach').write_text(f'{port} {self.sockets[1].fileno()} 1 3\n')
        self.port = port

    def close(self):
        if self.port is not None:
            (self.host / 'detach').write_text(str(self.port) + '\n')
            self.port = None
        if self.exported:
            # Peer shutdown is asynchronous. Explicit shutdown wakes both kernel
            # readers before removing the gadget configuration.
            for endpoint in self.sockets:
                try:
                    endpoint.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
            self.exported = False
        for endpoint in self.sockets:
            endpoint.close()
        self.sockets.clear()


class CompositeGadget:
    """Two boot keyboards, with per-interface LED control transfers.

    Owns only its newly created configfs subtree. No HID input is emitted while
    Linux owns the device. The caller must claim it in QEMU before sending input.
    """
    def __init__(self, backing=None):
        self.backing = backing
        self.path = Path('/sys/kernel/config/usb_gadget') / ('aluminos-' + str(os.getpid()))
        self.serial = 'aluminos-composite-' + str(os.getpid())
        self.directories = []
        self.links = []
        self.bound = False
        self.transport = None

    def mkdir(self, path):
        path.mkdir()
        self.directories.append(path)

    def close(self):
        if self.transport is not None:
            self.transport.close()
            self.transport = None
        if self.bound:
            (self.path / 'UDC').write_text('\n')
            self.bound = False
        for path in reversed(self.links):
            path.unlink()
        self.links.clear()
        for path in reversed(self.directories):
            path.rmdir()
        self.directories.clear()

    def create(self):
        candidates = [p for p in Path('/sys/class/udc').glob('usbip-vudc.*')
                      if not (p / 'function').read_text().strip()]
        if len(candidates) != 1:
            raise RuntimeError('Expected exactly one unused USB/IP UDC')
        try:
            self.mkdir(self.path)
            for name, value in {'idVendor':'0x1d6b', 'idProduct':'0x0104',
                                'bcdUSB':'0x0200', 'bcdDevice':'0x0100',
                                'max_speed':'high-speed'}.items():
                (self.path / name).write_text(value + '\n')
            strings = self.path / 'strings/0x409'
            self.mkdir(strings)
            for name, value in {'serialnumber':self.serial, 'manufacturer':'AluminOS',
                                'product':'Composite HID test fixture'}.items():
                (strings / name).write_text(value + '\n')
            config = self.path / 'configs/c.1'
            self.mkdir(config)
            for index in range(2):
                function = self.path / ('functions/hid.kbd' + str(index))
                self.mkdir(function)
                for name, value in {'protocol':1, 'subclass':1, 'report_length':8,
                                    'no_out_endpoint':1}.items():
                    (function / name).write_text(str(value) + '\n')
                (function / 'report_desc').write_bytes(KEYBOARD_REPORT)
                link = config / function.name
                link.symlink_to(function)
                self.links.append(link)
            if self.backing is not None:
                function = self.path / 'functions/mass_storage.disk'
                self.mkdir(function)
                (function / 'lun.0/cdrom').write_text('0\n')
                (function / 'lun.0/ro').write_text('0\n')
                (function / 'lun.0/nofua').write_text('0\n')
                (function / 'lun.0/file').write_text(str(self.backing) + '\n')
                link = config / function.name
                link.symlink_to(function)
                self.links.append(link)
            (self.path / 'UDC').write_text(candidates[0].name + '\n')
            self.bound = True
            self.transport = LocalUsbIp(candidates[0].name)
            self.transport.connect()
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                for device in Path('/sys/bus/usb/devices').glob('*'):
                    serial = device / 'serial'
                    try:
                        if serial.read_text().strip() == self.serial:
                            self.device = device
                            return device
                    except FileNotFoundError:
                        pass
                time.sleep(.02)
            raise TimeoutError('Composite gadget did not enumerate on host')
        except BaseException:
            self.close()
            raise


def probe(root):
    """Exercise actual configfs creation/enumeration/teardown, never host input."""
    directory = root / 'target/usb-gadget' / platform.release()
    directory = directory / f'probe-{time.time_ns()}-{os.getpid()}'
    directory.mkdir(parents=True)
    for name in ('libcomposite', 'usb_f_hid', 'usbip_vudc', 'vhci_hcd'):
        subprocess.run(['modprobe', name], check=True)
    if not Path('/sys/kernel/config/usb_gadget').is_dir():
        raise RuntimeError('configfs usb_gadget is not mounted')
    fixture = CompositeGadget()
    try:
        device = fixture.create()
        descriptors = (device / 'descriptors').read_bytes()
        (directory / 'host-descriptors.bin').write_bytes(descriptors)
        interfaces = sorted(device.glob(device.name + ':*'))
        if len(interfaces) != 2:
            raise RuntimeError('Host did not configure both HID interfaces')
        for interface in interfaces:
            for name, expected in (('bInterfaceClass','03'), ('bInterfaceSubClass','01'),
                                   ('bInterfaceProtocol','01'), ('bNumEndpoints','01')):
                if (interface / name).read_text().strip() != expected:
                    raise RuntimeError('Unexpected composite interface: ' + name)
        result = dict(kernel=platform.release(), device=device.name, interfaces=[p.name for p in interfaces],
                      descriptors_sha256=hashlib.sha256(descriptors).hexdigest(), native_guest_verified=False)
    finally:
        fixture.close()
    result['gadget_removed'] = not fixture.path.exists()
    result['artifacts'] = str(directory)
    (directory / 'probe.json').write_text(json.dumps(result, indent=2) + '\n')
    print(json.dumps(result, indent=2))


def module_path(name):
    result = subprocess.run(['modinfo', '-F', 'filename', name],
                            capture_output=True, text=True)
    if result.returncode:
        return None
    path = Path(result.stdout.strip())
    if not path.is_absolute() or not path.is_file():
        raise RuntimeError('modinfo returned an invalid module path: ' + name)
    return path


def prepare(root):
    release = platform.release()
    directory = root / 'target/usb-gadget' / release
    directory.mkdir(parents=True, exist_ok=True)
    prerequisites = {}
    for name in ('libcomposite', 'usb_f_hid', 'usbip_vudc', 'vhci_hcd'):
        path = module_path(name)
        if path is None:
            raise RuntimeError('Required gadget module missing: ' + name)
        vermagic = subprocess.check_output(['modinfo', '-F', 'vermagic', str(path)], text=True).strip()
        if not vermagic or vermagic.split()[0] != release:
            raise RuntimeError('Module vermagic does not match running kernel: ' + name)
        prerequisites[name] = str(path)
    result = dict(kernel=release, prerequisites=prerequisites, loaded=False,
                  transport='local USB/IP socket pair')
    (directory / 'preparation.json').write_text(json.dumps(result, indent=2) + '\n')
    print(json.dumps(result, indent=2))
    return result


def serve(uid, backing=None):
    """Narrow privileged fixture worker; stdin EOF always tears down the gadget."""
    import select
    import signal
    def terminate(_signal, _frame):
        raise SystemExit('Fixture terminated')
    signal.signal(signal.SIGTERM, terminate)
    for name in ('libcomposite', 'usb_f_hid', 'usbip_vudc', 'vhci_hcd'):
        subprocess.run(['modprobe', name], check=True)
    if backing is not None:
        from usb_input import storage_fixture
        backing = Path(backing).resolve(strict=True)
        if backing.read_bytes() != storage_fixture():
            raise RuntimeError('Backing file does not match disposable storage fixture')
    fixture = CompositeGadget(backing)
    descriptors = []
    if list(Path('/sys/class/hidg').glob('*')):
        raise RuntimeError('Fixture requires unused HID gadget functions')
    try:
        device = fixture.create()
        nodes = sorted(Path('/dev').glob('hidg*'))
        if len(nodes) != 2:
            raise RuntimeError('Expected two new HID gadget nodes')
        descriptors = [os.open(node, os.O_RDWR | os.O_NONBLOCK) for node in nodes]
        bus = int((device / 'busnum').read_text())
        address = int((device / 'devnum').read_text())
        usb_node = Path(f'/dev/bus/usb/{bus:03}/{address:03}')
        os.chown(usb_node, uid, -1)
        os.chmod(usb_node, 0o600)
        print(json.dumps(dict(bus=bus, address=address, serial=fixture.serial)), flush=True)
        for line in sys.stdin:
            request = json.loads(line)
            command = request['command']
            if command == 'close':
                break
            if command == 'write':
                interfaces = list(device.glob(device.name + ':*'))
                if len(interfaces) != (3 if backing else 2) or any(not (i / 'driver').is_symlink() or (i / 'driver').resolve().name != 'usbfs' for i in interfaces):
                    raise RuntimeError('Refusing input before QEMU claims both interfaces')
                index = request['interface']
                if index not in (0, 1):
                    raise ValueError('Invalid HID interface')
                report = bytes(request['report'])
                if len(report) != 8:
                    raise ValueError('Invalid keyboard report size')
                fd = descriptors[index]
                if not select.select([], [fd], [], 3)[1]:
                    raise TimeoutError('HID report queue did not drain')
                if os.write(fd, report) != len(report):
                    raise RuntimeError('Short HID report write')
                result = {'written': True}
            elif command == 'leds':
                result = []
                for fd in descriptors:
                    reports = []
                    while select.select([fd], [], [], 0)[0]:
                        reports.append(os.read(fd, 64).hex())
                    result.append(reports)
            else:
                raise ValueError('Unknown fixture command')
            print(json.dumps(result), flush=True)
    finally:
        for fd in descriptors:
            os.close(fd)
        fixture.close()


if __name__ == '__main__':
    root = Path(__file__).resolve().parents[1]
    if len(sys.argv) in (3,4) and sys.argv[1] == '--serve':
        serve(int(sys.argv[2]),sys.argv[3] if len(sys.argv)==4 else None)
    elif sys.argv[1:] == ['--probe']:
        probe(root)
    elif not sys.argv[1:]:
        prepare(root)
    else:
        raise SystemExit('usage: usb_gadget.py [--probe]')
