#!/usr/bin/env python3
"""Spark2-only disposable real-kernel/C++ link; no activation or guest claim."""
import ast
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess

assert socket.gethostname() == 'spark-a862'
root = Path(__file__).resolve().parents[2]
assert root.parent.name == 'AluminOS-runs' and root.name.startswith('cxx-link.')
out = root / 'target/cxx-link'
out.mkdir(parents=True, exist_ok=False)
inputs = out / 'inputs'
inputs.mkdir()
entry = root / 'personality/libc/native-entry/evidence'
command = json.loads((entry / 'sections-x86_64/04/after.command.json').read_text())['argv']
pins = {x['path']: x['sha256'] for x in json.loads((entry / 'x86_64/hashes.json').read_text())}
replacements = dict(line.split()[::-1] for line in (entry / 'sections-x86_64/04/artifacts.sha256').read_text().splitlines())
archives = command[command.index('--start-group')+1:command.index('--end-group')]
copied = []
identities = []
for value in archives:
    path = Path(value)
    expected = replacements[path.name] if path.parent.name == 'x86_64-native-entry-sections-04' else pins[value]
    destination = inputs / path.name
    shutil.copyfile(path, destination)
    actual = hashlib.sha256(destination.read_bytes()).hexdigest()
    assert actual == expected, (path, actual, expected)
    destination.chmod(0o444)
    copied.append(str(destination))
    identities.append({'source': value, 'input': str(destination), 'sha256': actual})
(out / 'inputs.json').write_text(json.dumps(identities, indent=2)+'\n')
tree = ast.parse((root / 'tests/personality-backend/verify-spark.py').read_text())
fixture = next(ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign) and any(isinstance(t, ast.Name) and t.id == 'fixture' for t in n.targets))
fixture += '''
// Retain real publication so whole-program optimization cannot replace every
// unused export with its early-fatal path. This link fixture never calls it.
#[unsafe(no_mangle)]
pub fn personality_link_install(
    runtime: &'static aluminos_libc_native_runtime::activation::Runtime<personality_backend_fixture::Backend,64,256,32>
) -> aluminos_libc_native_runtime::native::Result<()> {
    PERSONALITY_BACKEND_FIXTURE.install(runtime)
}
'''
paths = [root / 'kernel/src/main.rs', root / 'kernel/Cargo.toml', root / 'Cargo.toml']
originals = [p.read_text() for p in paths]
try:
    paths[0].write_text(originals[0] + fixture)
    paths[1].write_text(originals[1] + '\naluminos-libc-native-runtime = { path = "../personality/libc/runtime" }\n')
    paths[2].write_text(originals[2].replace('[workspace]', '[workspace]\nexclude = ["personality/libc/runtime"]', 1))
    roots = ['aluminos_native_entry_v1', 'aluminos_libc_tcb_layout_v1', 'aluminos_libc_construct_tcb_v1', 'aluminos_libc_publish_initial_tls_v1', '_ZN5mlibc9init_libcEv']
    roots.append('personality_link_install')
    args = [str(Path.home()/'.cargo/bin/cargo'), '+nightly-2026-10-26', 'rustc', '-p', 'aluminos-kernel', '--release', '--features', 'test-threads', '--target', 'x86_64-unknown-none', '-Zbuild-std=core,alloc', '-Zbuild-std-features=', '-j8', '--']
    link = ['--no-undefined', '--error-limit=0', '--Map='+str(out/'kernel.map')]
    link += ['--undefined='+symbol for symbol in roots]
    link += ['--start-group'] + copied + ['--end-group']
    args += ['-Clink-arg='+value for value in link]
    (out / 'command.json').write_text(json.dumps(args, indent=2)+'\n')
    selected = [root/'arch/x86_64/linker.ld', root/'kernel/src/personality_backend.rs'] + sorted((root/'personality/libc/runtime/src').glob('*.rs')) + paths
    (out/'source.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root))+'\n' for p in selected))
    with (out/'link.log').open('w') as log:
        result = subprocess.run(args, cwd=root, stdout=log, stderr=subprocess.STDOUT, env={**os.environ, 'CARGO_BUILD_JOBS':'8'})
    (out/'exit-status').write_text(str(result.returncode)+'\n')
    print((out/'link.log').read_text()[-12000:])
    raise SystemExit(result.returncode)
finally:
    for path, original in zip(paths, originals):
        path.write_text(original)
