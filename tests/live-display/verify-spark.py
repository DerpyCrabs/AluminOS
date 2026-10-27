#!/usr/bin/env python3
"""Run in an isolated Spark2/3 checkout only. No guests or ARM target builds.
Host fixture compiles exact production API methods and display stores, replacing
only SFENCE with a host compiler fence. Owner shell is not takeover evidence.
Full x86 kernel compilation below retains the unmodified production bodies.
"""
import hashlib, importlib.util, os, pathlib, re, socket, subprocess, sys
assert socket.gethostname() in ('spark-a862', 'spark-acb5'), 'approved Sparks only'
root = pathlib.Path(__file__).resolve().parents[2]
assert root.name.startswith('AluminOS-live-display-'), 'disposable checkout required'
os.chdir(root)
os.environ['PATH'] = str(pathlib.Path.home()/'.cargo/bin') + ':' + os.environ['PATH']
os.environ['CARGO_BUILD_JOBS'] = '8'
evidence = root/'tests/live-display/evidence'
evidence.mkdir(exist_ok=True)
def run(name, args, success=True):
    p = subprocess.run(args, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (evidence/name).write_text(p.stdout)
    print(name, p.returncode, flush=True)
    if (p.returncode == 0) != success:
        print(p.stdout[-12000:]); sys.exit(1)
    return p.stdout
fixture = root/'tests/live-display/generated'
(fixture/'src').mkdir(parents=True, exist_ok=True)
(fixture/'Cargo.toml').write_text('''[workspace]
[package]
name = "live-display-fixture"
version = "0.0.0"
edition = "2024"
[dependencies]
aluminos-display = { path = "../../../drivers/display" }
aluminos-scene = { path = "../../../ui/scene" }
aluminos-memory = { path = "../../../kernel/memory" }
''')
template = (root/'tests/live-display/host-tests.rs').read_text()
def generate(source):
    methods = source.split('    /// Lend the exclusively retained mapping once;', 1)[1]
    methods = '    /// Lend the exclusively retained mapping once;' + methods.split('    /// Last successful actual-root inspection;', 1)[0]
    (fixture/'src/lib.rs').write_text(template.replace('        // PRODUCTION_METHODS', methods))
display = (root/'arch/x86_64/display.rs').read_text()
fence = 'unsafe { core::arch::asm!("sfence", options(nostack, preserves_flags)); }'
assert display.count(fence) == 1
(fixture/'src/display.rs').write_text(display.replace(fence,
    'core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);'))
cmd = ['cargo', 'test', '-j', '8', '--manifest-path', str(fixture/'Cargo.toml'), '--lib']
generate((root/'tests/live-display/before-memory.rs').read_text())
red = run('red-api.log', cmd, False)
assert 'no method named `present_display`' in red
generate((root/'arch/x86_64/memory.rs').read_text())
run('green-api.log', cmd)
base = (fixture/'src/lib.rs').read_text()
for name, body in {
    'external-borrow': 'let mut out = a.claim_display().unwrap(); a.present_display(f).unwrap(); out.present(f).unwrap();',
    'second-claim': 'let mut out = a.claim_display().unwrap(); let _other = a.claim_display(); out.present(f).unwrap();',
}.items():
    (fixture/'src/lib.rs').write_text(base + '\nfn cannot_alias(a: &mut Active, f: &Frame) { ' + body + ' }\n')
    log = run(name+'.log', cmd, False)
    assert 'E0499' in log and 'cannot borrow' in log
(fixture/'src/lib.rs').write_text(base)
# Apply the proposed Host patch ONLY in this isolated copy, then force a real
# reference so linker GC cannot make a successful build merely dead-code proof.
run('host-patch.log', ['git', 'apply', 'tests/live-display/host-present-frame.patch'])
p = root/'kernel/src/main.rs'
p.write_text(p.read_text() + '''
#[unsafe(no_mangle)]
#[inline(never)]
pub fn fixture_present_frame(host: &acpi_host::BootstrapHost, frame: &aluminos_scene::Frame)
    -> Result<(), arch::memory::Error> { host.present_frame(frame) }
''')
run('x86-build.log', ['cargo', 'rustc', '-j', '8', '-p', 'aluminos-kernel',
    '--target', 'x86_64-unknown-none', '--', '-C', 'link-arg=--undefined=fixture_present_frame'])
elf = root/'target/x86_64-unknown-none/debug/aluminos-kernel'
symbols = run('x86-symbols.log', ['llvm-nm', '--demangle', str(elf)])
for symbol in ['fixture_present_frame', 'BootstrapHost>::present_frame',
               'Active>::present_display', 'Active>::borrow_display']:
    assert symbol in symbols, symbol
dis = run('x86-disassembly.log', ['llvm-objdump', '-d', '--demangle', str(elf)])
blocks = re.split(r'\n(?=[0-9a-f]+ <)', dis)
def body(name):
    matches = [b for b in blocks if b.splitlines()[0].endswith(name + '>:')]
    assert len(matches) == 1, name
    return matches[0]
present = body('<aluminos_kernel::arch::memory::Active>::present_display')
borrow = body('<aluminos_kernel::arch::memory::Active>::borrow_display')
writer = body('<aluminos_kernel::arch::display::BootDisplay as aluminos_display::DisplayOutput>::present')
assert 'Active>::borrow_display>' in present and 'DisplayOutput>::present>' in present
assert 'VerifiedTables<' in borrow and '>::is_none>' in borrow
assert 'BootDisplay>::new>' in borrow
assert 'sfence' in writer and 'present_words' in writer
selected = [b for b in blocks if any(x in b.splitlines()[0] for x in
    ['fixture_present_frame', 'BootstrapHost>::present_frame', 'Active>::present_display',
     'Active>::borrow_display', 'BootDisplay as aluminos_display::DisplayOutput>::present'])]
(evidence/'x86-retained-bodies.log').write_text('\n'.join(selected))
spec = importlib.util.spec_from_file_location('policy', root/'scripts/arch-check.py')
policy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(policy)
records = []
for rel in ['arch/x86_64/memory.rs', 'arch/x86_64/display.rs']:
    source = (root/rel).read_text()
    count = len(re.findall(r'\bunsafe\b', policy.code_only(source)))
    records.append(f'{rel}: {count} unsafe tokens')
for rel in ['arch/x86_64/memory.rs', 'arch/x86_64/display.rs',
            'tests/live-display/host-present-frame.patch',
            'target/x86_64-unknown-none/debug/aluminos-kernel']:
    records.append(hashlib.sha256((root/rel).read_bytes()).hexdigest() + '  ' + rel)
(evidence/'inventory.log').write_text('\n'.join(records) + '\n')
run('x86-elf.log', ['file', str(elf)])
print('PASS: 5 host tests, 2 borrow compile failures, missing-API red, retained x86 bodies; no guests')
