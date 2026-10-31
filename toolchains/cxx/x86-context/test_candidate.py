"""Replay immutable draft admission and descriptor/evidence rejection on mind."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import tempfile

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('x86_context_candidate_controls', HERE/'package.py')
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


def run(candidate, expected, output):
    output.mkdir(parents=True, exist_ok=False)
    original = package.sha(candidate/'descriptor.json')
    package.verify(candidate, expected)
    cases = []
    def reject(name, path, digest):
        try:
            package.verify(path, digest)
        except (ValueError, KeyError) as error:
            cases.append(dict(case=name, rejected=True, error=str(error)))
        else:
            raise AssertionError(name+' unexpectedly admitted')
    reject('wrong descriptor hash', candidate, '0'*64)
    for name, edit in (
        ('accepted promotion', lambda d: d.update(accepted=True)),
        ('wrong parent', lambda d: d.update(parent_descriptor_sha256='0'*64)),
        ('wrong architecture', lambda d: d.update(architecture='aarch64')),
        ('missing caller', lambda d: d['evidence'].pop('evidence/compiled/Interpreter/base.o')),
        ('extra file', lambda d: None),
        ('symlink runtime', lambda d: None),
    ):
        temporary = output/name.replace(' ', '-')
        shutil.copytree(candidate, temporary, copy_function=os.link)
        temporary.chmod(0o755)
        path = temporary/'descriptor.json'
        descriptor = json.loads(path.read_text())
        edit(descriptor)
        # Replace the link instead of modifying an immutable candidate inode.
        path.unlink()
        path.write_text(json.dumps(descriptor, indent=2)+'\n')
        digest = package.sha(path)
        if name == 'missing caller':
            # Removing the manifest entry alone must not hide that the actual
            # preserved evidence/object has changed. Preserve original bytes.
            evidence = temporary/'evidence/compiled/Interpreter/base.o'
            evidence.parent.chmod(0o755)
            evidence.unlink()
            evidence.write_bytes(b'wrong predecessor')
        elif name == 'extra file':
            (temporary/'unexpected-input').write_bytes(b'undeclared')
        elif name == 'symlink runtime':
            runtime = temporary/'allocator-bridge.o'
            runtime.unlink()
            runtime.symlink_to(candidate/'allocator-bridge.o')
        reject(name, temporary, digest)
    frozen = output/'frozen'
    package.freeze(candidate, expected, frozen)
    descriptor = json.loads((candidate/'descriptor.json').read_text())
    assert json.loads((frozen/'inputs-manifest.json').read_text()) == descriptor['inputs']
    for row in descriptor['inputs']:
        assert package.sha(frozen/row['name']) == row['sha256']
    assert package.sha(frozen/'x86-context-descriptor.json') == expected
    assert (frozen/'link-inputs.txt').read_text().splitlines() == [row['name'] for row in descriptor['inputs'] if row['kind'] != 'resources']
    for name, digest in descriptor['evidence'].items():
        assert package.sha(frozen/'x86-context-evidence'/Path(name).relative_to('evidence')) == digest
    reject_overwrite = False
    try: package.freeze(candidate, expected, frozen)
    except ValueError: reject_overwrite = True
    assert reject_overwrite
    assert package.sha(candidate/'descriptor.json') == original == expected
    (output/'results.json').write_text(json.dumps(dict(positive=True, negatives=cases, immutable_original_preserved=True, freeze_all_inputs_and_evidence=True), indent=2)+'\n')
    print(json.dumps(dict(positive=True, negative_controls=len(cases), output=str(output)), indent=2))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('candidate', type=Path)
    parser.add_argument('sha256')
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    run(args.candidate.resolve(strict=True), args.sha256, args.output.resolve())
