"""Read the kernel's 8x16 boot glyphs from the actual QEMU scanout."""
import re
import sys
import time


def check(qmp, directory, root, deadline, application):
    sys.path.insert(0, str(root/'tests/desktop-ux'))
    from oracle import parse_ppm
    font = (root/'resources/fonts/cjk/boot-ascii.bin').read_bytes()
    glyphs = {font[i:i+16]: chr(32+i//16) for i in range(0, len(font), 16)}
    capture = directory/'boot-console.ppm'
    echoed = None
    lease = None
    block_ready = False
    while time.monotonic() < deadline:
        qmp.call('screendump', {'filename': str(capture)})
        width, height, pixels = parse_ppm(capture.read_bytes())
        lines = []
        for y in range(0, height-15, 16):
            line = []
            for x in range(0, min(width-7, 768), 8):
                glyph = bytearray()
                for row in range(16):
                    start = ((y+row)*width+x)*3
                    glyph.append(sum((value == 255) << (7-i) for i,value in enumerate(pixels[start:start+24:3])))
                line.append(glyphs.get(bytes(glyph), '?'))
            lines.append(''.join(line).rstrip())
        text = '\n'.join(lines)
        (directory/'boot-console.txt').write_text(text)
        if application == 'boot-network':
            for line in lines:
                receipt = re.fullmatch(r'AluminOS: early journal echoed bytes=([1-9][0-9]*)', line)
                if receipt:
                    echoed = int(receipt[1])
                address = re.fullmatch(r'AluminOS: early USB Ethernet DHCP ([0-9.]+/[0-9]+)', line)
                if address:
                    lease = address[1]
                block_ready |= line.startswith('AluminOS: boot-startup stage=block-ready ')

            if 'AluminOS: TEST FAIL' in lines or any('AluminOS: kernel panic' in line for line in lines):
                failure = next((line for line in lines if line.startswith('AluminOS: ACPI runtime failure=')), 'guest failed')
                phase = f'after echo of {echoed} journal bytes' if echoed else 'before journal acknowledgement'
                raise RuntimeError(f'{failure} {phase}; see boot-console.txt')
            if echoed and lease and block_ready:
                return {'width': width, 'height': height, 'journal_echo_bytes': echoed, 'dhcp': lease,
                        'usb_session_closed': True, 'block_ready': True}

        input_probe_finished = any(line.startswith('AluminOS: boot-startup stage=input-ready ') for line in lines)
        if (application == 'boot-console' and input_probe_finished
                and 'AluminOS: ACPI runtime failure=MissingDevice' in lines
                and 'AluminOS: TEST FAIL' in lines):
            return {'width':width,'height':height,'visible_error':'MissingDevice'}
        time.sleep(.1)
    raise TimeoutError(f'{application} timed out (acknowledged journal bytes={echoed}); see boot-console.txt')
