#!/usr/bin/env python3
"""Isolated Spark2/3 only. Pure host tests and real x86 kernel compile; no VM."""
from pathlib import Path
import os, socket, subprocess, hashlib, json, sys
assert socket.gethostname() in ('spark-a862', 'spark-acb5')
root = Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-backend-0060/source' in str(root)
os.chdir(root)
os.environ['CARGO_BUILD_JOBS'] = '8'
evidence = root/'tests/personality-backend/evidence'; evidence.mkdir(exist_ok=True)
base = [str(Path.home()/'.cargo/bin/cargo'), '+nightly-2026-10-26']
commands = json.loads((evidence/'commands.json').read_text()) if (evidence/'commands.json').exists() else []
def run(name, command, success=True):
    commands.append(command)
    (evidence/'commands.json').write_text(json.dumps(commands, indent=2)+'\n')
    p = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (evidence/name).write_bytes(p.stdout)
    print(name, p.returncode, flush=True)
    assert (p.returncode == 0) == success, p.stdout.decode()[-12000:]
    if not success: assert b'test result: FAILED' in p.stdout, p.stdout.decode()
test = base + ['test', '--manifest-path', 'tests/personality-backend/Cargo.toml', '-j8']
source = root/'kernel/src/personality_backend.rs'; original = source.read_text()
try:
    if '--x86-only' not in sys.argv and '--symbols-only' not in sys.argv:
        source.write_text(original.replace('if e.users == 0 { *slot = None; }', 'if true { *slot = None; }'))
        run('red-token-lifetime.log', test, False)
finally: source.write_text(original)
if '--x86-only' not in sys.argv and '--symbols-only' not in sys.argv: run('green-host.log', test)
# This fixture compiles the actual production BootstrapHost, Frames, ClockIrq,
# Scheduler, native backend implementation and associated resource types. Never
# construct fake hardware authority. Only the isolated copy gets module/deps.
main = root/'kernel/src/main.rs'; oldmain = main.read_text()
manifest = root/'kernel/Cargo.toml'; oldmanifest = manifest.read_text()
workspace = root/'Cargo.toml'; oldworkspace = workspace.read_text()
fixture = '''
#[path = "personality_backend.rs"]
mod personality_backend_fixture;
extern "C" fn personality_backend_early_fatal() -> ! {
    component_runtime::fatal("personality-backend-compile-fixture")
}
aluminos_libc_native_runtime::export_runtime!(
    PERSONALITY_BACKEND_FIXTURE, personality_backend_fixture::Backend, 64, 256, 32,
    personality_backend_early_fatal
);
#[allow(dead_code)]
fn personality_browser_configuration(runtime: &aluminos_libc_native_runtime::activation::Runtime<personality_backend_fixture::Backend,64,256,32>, config:aluminos_libc_native_runtime::browser::BrowserConfig) -> aluminos_libc_native_runtime::native::Result<()> {
    runtime.configure_browser(config)
}
#[allow(dead_code)]
fn personality_backend_boundary(
    host: &'static acpi_host::BootstrapHost,
    frames: &'static frame_owner::Frames,
    scheduler: &'static personality_backend_fixture::NativeScheduler,
    component: personality_backend_fixture::AssignedComponentId,
    policy: personality_backend_fixture::PermissionPolicy,
    hooks: personality_backend_fixture::Hooks,
) -> aluminos_libc_native_runtime::native::Result<personality_backend_fixture::Backend> {
    // Compile-only caller with authentic parameter types; never executed.
    let mut backend = unsafe { personality_backend_fixture::Backend::new(host, frames, scheduler, component, policy, 2_000_000, hooks)? };
    let resources = [personality_backend_fixture::ResourceFile { path: b"/res/fixture", data: b"owned compile fixture" }];
    backend.install_resources(&resources)?;
    Ok(backend)
}
'''
try:
    main.write_text(oldmain + fixture)
    workspace.write_text(oldworkspace.replace('[workspace]', '[workspace]\nexclude = ["personality/libc/runtime"]', 1))
    if 'aluminos-libc-native-runtime' not in oldmanifest:
        manifest.write_text(oldmanifest + '\naluminos-libc-native-runtime = { path = "../personality/libc/runtime" }\n')
    if '--symbols-only' not in sys.argv: run('x86-check.log', base + ['check', '-p', 'aluminos-kernel', '--features', 'test-threads', '--target', 'x86_64-unknown-none', '-j8'])
    if '--symbols-only' not in sys.argv: run('x86-object.log', base + ['rustc', '-p', 'aluminos-kernel', '--features', 'test-threads', '--target', 'x86_64-unknown-none', '-j8', '--', '--emit=obj'])
    objects = sorted((root/'target/x86_64-unknown-none/debug/build/aluminos-kernel').glob('*/out/aluminos_kernel.o'))
    assert objects, 'no emitted production kernel object'
    run('x86-symbols.log', ['llvm-nm', '--defined-only'] + list(map(str, objects)))
    symbols = (evidence/'x86-symbols.log').read_text()
    expected = (root/'tests/personality-backend/expected-exports.txt').read_text().splitlines()
    found = [line.split()[-1] for line in symbols.splitlines() if line.split() and line.split()[-1].startswith('aluminos_libc_')]
    assert sorted(found) == sorted(expected), (found, expected)
    (evidence/'export-check.txt').write_text(str(len(expected))+' expected native libc C exports defined by actual Backend instantiation. Object only: not a link, activation, or guest proof.\n')
finally:
    main.write_text(oldmain); manifest.write_text(oldmanifest); workspace.write_text(oldworkspace)
(evidence/'fixture.rs.txt').write_text(fixture)
(evidence/'commands.json').write_text(json.dumps(commands, indent=2)+'\n')
paths = ['kernel/src/personality_backend.rs','personality/libc/runtime/src/native.rs','kernel/scheduler/src/lib.rs','kernel/src/thread_runtime.rs','kernel/src/frame_owner.rs','kernel/src/acpi_host.rs','services/filesystem/src/lib.rs','tests/personality-backend/helpers.rs','tests/personality-backend/browser_calls.rs','tests/personality-backend/expected-exports.txt'] + [str(p.relative_to(root)) for p in sorted((root/'personality/libc/runtime/src').glob('*.rs')) if p.name != 'native.rs']
(evidence/'tested.sha256').write_text(''.join(hashlib.sha256((root/p).read_bytes()).hexdigest()+'  '+p+'\n' for p in paths))
