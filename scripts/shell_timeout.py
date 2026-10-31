"""Bounded, read-only post-timeout debugger capture through the owned QMP peer."""
import json
from pathlib import Path
import re
import subprocess


def attached_snapshot(stdout):
    """Require real remote register output and successful detach, not exit0 alone."""
    text = stdout.decode(errors='replace')
    return (re.search(r'^x0\s+0x[0-9a-f]+\b', text, re.M) is not None
            and re.search(r'^pc\s+0x[0-9a-f]+\b', text, re.M) is not None
            and re.search(r'(?:Inferior .* detached|Detaching from program:)', text) is not None)


def commands(socket, registers):
    # HMP exposes the interrupted visitor/FP even when the fatal vector switches SP.
    values = {}
    for text in registers.values():
        for name, value in re.findall(r'\b(X(?:19|29))=([0-9a-fA-F]{16})\b', text):
            values.setdefault(name, int(value, 16))
    result = ['set pagination off', 'set confirm off', 'set auto-load off',
              'set debuginfod enabled off', 'set remotetimeout 3',
              f'target remote {socket}', 'info all-registers',
              'maintenance print xml-tdesc']
    result += [f'p/x ${name}' for name in ('ELR_EL1', 'ESR_EL1', 'FAR_EL1', 'SPSR_EL1', 'SP_EL0')]
    for name, count in (('X19', 16), ('X29', 24)):
        if name in values:
            result.append(f'x/{count}gx 0x{values[name]:x}')
    # Addresses from the exact frozen build13 ELF, not portable symbol claims.
    result += ['x/10gx 0xffffffff834c79d8', 'x/gx 0xffffffff89619a80', 'detach']
    return result


def capture(call, sockets, out, registers, run=subprocess.run):
    socket = Path(sockets)/'gdb'
    metadata = {'policy': 'read-only timeout snapshot; no steps, writes or inferior calls',
                'address_scope': 'aarch64 immutable build13 only', 'socket': str(socket)}
    try:
        metadata['hmp'] = call('human-monitor-command', {'command-line': f'gdbserver unix:{socket},server=on,wait=off'})
        argv = ['/usr/bin/gdb', '-nx', '-q', '-batch', '-iex', 'set auto-load off']
        for command in commands(socket, registers):
            argv += ['-ex', command]
        metadata['argv'] = argv
        try:
            result = run(argv, capture_output=True, timeout=18)
            metadata['returncode'] = result.returncode
            stdout, stderr = result.stdout, result.stderr
        except subprocess.TimeoutExpired as error:
            metadata['timeout_seconds'] = 18
            stdout, stderr = error.stdout or b'', error.stderr or b''
        (out/'gdb.stdout').write_bytes(stdout)
        (out/'gdb.stderr').write_bytes(stderr)
        metadata['attached_register_snapshot_and_detach'] = attached_snapshot(stdout)
    except Exception as error:
        metadata['error'] = repr(error)
    finally:
        # QEMU owns this server; stop it through the same peer even on GDB failure.
        try:
            metadata['cleanup'] = call('human-monitor-command', {'command-line': 'gdbserver none'})
        except Exception as error:
            metadata['cleanup_error'] = repr(error)
        (out/'gdb.json').write_text(json.dumps(metadata, indent=2)+'\n')
    return metadata
