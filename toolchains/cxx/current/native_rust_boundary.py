# SPDX-License-Identifier: MIT
"""Keep the separately built native Rust runtime's compiler hooks private."""
import hashlib
import json
from pathlib import Path
import re
import subprocess


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def derive(source, output, llvm, env=None):
    source, output, llvm = (Path(p).resolve() for p in (source, output, llvm))
    nm, objcopy = llvm/'llvm-nm', llvm/'llvm-objcopy'
    identity = {str(p): sha(p) for p in (source, nm, objcopy, Path(__file__))}
    destination = output/source.name
    proof = output/'native-rust-boundary.json'
    if proof.is_file() and destination.is_file():
        old = json.loads(proof.read_text())
        if old.get('identity') == identity and old.get('archive_sha256') == sha(destination):
            return destination, proof
    output.mkdir(parents=True, exist_ok=True)

    def symbols(archive, defined=False):
        command = [nm, '--just-symbol-name', '--extern-only']
        if defined:
            command.append('--defined-only')
        result = subprocess.run([*command, archive], env=env, capture_output=True, text=True, check=True)
        return {line.strip() for line in result.stdout.splitlines()
                if line.strip() and not line.rstrip().endswith(':')}

    # rustc gives these hooks a compiler-wide namespace, shared by otherwise
    # independent target runtimes. Rename definitions and cross-member references
    # together; allocator, panic and abort calls must stay inside this closure.
    defined = symbols(source, True)
    hooks = sorted(s for s in defined if re.fullmatch(r'_R\w*_7___rustc\d+\w+', s))
    for required in ('17rust_begin_unwind', '26___rust_alloc_error_handler'):
        if not any(s.endswith(required) for s in hooks):
            raise ValueError('native Rust runtime lacks compiler hook: '+required)
    mapping = {s: 'aluminos_native_private_'+s for s in hooks}
    mapping_file = output/'compiler-hooks.map'
    mapping_file.write_text(''.join(f'{old} {new}\n' for old, new in mapping.items()))
    temporary = output/(source.name+'.temporary')
    try:
        subprocess.run([objcopy, '--redefine-syms='+str(mapping_file), source, temporary], env=env, check=True)
        after = symbols(temporary, True)
        if after != (defined-set(mapping)) | set(mapping.values()):
            raise ValueError('native Rust boundary changed unrelated public definitions')
        if set(mapping) & symbols(temporary):
            raise ValueError('native Rust boundary retained shared compiler-hook references')
        temporary.replace(destination)
    finally:
        temporary.unlink(missing_ok=True)
    proof.write_text(json.dumps(dict(schema=1, identity=identity, symbols=mapping,
        archive_sha256=sha(destination)), indent=2)+'\n')
    return destination, proof
