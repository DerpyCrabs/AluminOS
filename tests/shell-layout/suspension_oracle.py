"""Scalar suspension qualifier; actual pixel/viewport checks remain mode_oracle."""
import re


def check(serial, physical=(1024, 64), logical=(1024, 768)):
    expected = f'output-suspended physical={physical[0]}x{physical[1]} logical={logical[0]}x{logical[1]}'
    if expected not in serial:
        raise ValueError('unsupported physical and retained logical mode proof missing')
    serial = serial[serial.index(expected):]
    if any(marker in serial for marker in ('TEST FAIL', 'VERIFICATION FAILED', 'owner-failure', 'browser-fatal', 'output-resumed')):
        raise ValueError('failed or out-of-phase suspension')
    reports = sum(map(int, re.findall(r'output-suspended-drain reports=(\d+)', serial)))
    if reports < 5:
        raise ValueError('physical reports were not drained during suspension')
    if 'surface-composition damage-' in serial or re.search(rf'Shell viewport view=\d+ width={physical[0]} height={physical[1]}\b', serial):
        raise ValueError('incompatible presentation or viewport while suspended')
    if not re.search(r'ViewKey .*key: LeftControl, state: Released, modifiers: 0.*Completed', serial):
        raise ValueError('delivered modifier release missing')
    if not re.search(r'ViewPointer .*kind: 1,.*buttons: 0.*Completed', serial):
        raise ValueError('delivered pointer release missing')
    return {'reports': reports, 'physical': list(physical), 'logical': list(logical)}
