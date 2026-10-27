#!/usr/bin/env python3
"""Isolated Spark3 only. Native model tests + x86 release compile/link; no guest."""
import os, pathlib, socket, subprocess
assert socket.gethostname() == 'spark-acb5'
root = pathlib.Path(__file__).resolve().parents[2]
assert root.name == 'AluminOS-scheduler-0034'
os.chdir(root)
os.environ['PATH'] = str(pathlib.Path.home()/'.cargo/bin') + ':' + os.environ['PATH']
os.environ['CARGO_BUILD_JOBS'] = '8'
out = root/'kernel/scheduler/evidence'
def run(name, command, success=True):
    p = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (out/name).write_text(p.stdout)
    print(name, p.returncode, flush=True)
    assert (p.returncode == 0) == success, p.stdout[-5000:]
    return p.stdout
# Red source gate: deleting the adapter guard must fail even though the kernel
# still compiles. Restore production code before every compile or model check.
p = root/'kernel/src/thread_runtime.rs'; original = p.read_text()
try:
    p.write_text(original.replace('if !crate::component_runtime::native_threads_allowed()', 'if false'))
    run('x86-red-panic-gate.log', ['python3', 'kernel/scheduler/source_gates.py'], False)
finally: p.write_text(original)
run('x86-green-source-gates.log', ['python3', 'kernel/scheduler/source_gates.py'])
p = root/'kernel/scheduler/src/lib.rs'; original = p.read_text()
try:
    p.write_text(original.replace('if d <= now', 'if d < now'))
    log = run('x86-red-deadline.log', ['cargo','test','--release','-j','8','-p','aluminos-scheduler','deadline_equality'], False)
    assert 'FAILED' in log and 'assertion' in log
finally: p.write_text(original)
# The additional join regression must reject unmasked off-stack destruction.
p = root/'kernel/scheduler/src/lib.rs'; original = p.read_text()
needle = '            let _mask = Mask(&self.host, Some(self.host.disable()));\n            drop(slot);'
assert needle in original
try:
    p.write_text(original.replace(needle, '            drop(slot);'))
    log = run('x86-red-join-mask.log', ['cargo','test','--release','-j','8','-p','aluminos-scheduler','join_destroys_retained'], False)
    assert 'join destruction requires heap mask' in log
finally: p.write_text(original)
run('x86-green-model.log', ['cargo','test','--release','-j','8','-p','aluminos-scheduler','--lib'])
# Compile only the x86 context test module, not the architecture crate's ARM
# modules. Host layout tests never execute privileged assembly or ARM context.
fixture = out/'x86-layout-tests'
run('x86-layout-compile.log', ['rustc','--edition=2024','--test','-O','tests/architecture/src/context_tests.rs','-o',str(fixture)])
run('x86-layout.log', [str(fixture)])
run('x86-integration-build.log', ['cargo','build','--release','-j','8','-p','aluminos-kernel','--features','test-threads','--target','x86_64-unknown-none'])
elf = root/'target/x86_64-unknown-none/release/aluminos-kernel'
nm = run('x86-integration-symbols.log', ['llvm-nm',str(elf)])
assert 'aluminos_context_switch_x86' in nm and 'aluminos_thread_start_x86' in nm
undefined = run('x86-integration-undefined.log', ['llvm-nm','--undefined-only',str(elf)])
assert not undefined.strip()
print('PASS: focused model/layout and actual x86 production main release link; guest pending')
