"""Build the image-request repair over the existing x86 browser-close inputs."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[3]
PARENT = 'f106cbafdcef5a5d8952de74ce62d39978ccd96c7dd92efb8606c15ba959dfde'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def build(parent, sdk, output):
    if sha(parent / 'descriptor.json') != PARENT or output.exists():
        raise ValueError('exact predecessor and fresh output required')
    recipe = load('image_ownership', ROOT / 'toolchains/cxx/image-request-ownership/prepare.py')
    archive = load('image_archive', ROOT / 'toolchains/cxx/gc-root-diagnostic/package_context.py')
    relative = 'Libraries/LibWeb/HTML/HTMLImageElement.cpp'
    original = sdk / 'native-source/ladybird' / relative
    changed = recipe.patch(original.read_text())
    output.mkdir(parents=True)
    source = output / 'source' / relative
    source.parent.mkdir(parents=True)
    source.write_text(changed)
    database = sdk / 'build/x86_64-browser/compile_commands.json'
    rows = [row for row in json.loads(database.read_text()) if row['file'].endswith('/' + relative)]
    if len(rows) != 1:
        raise ValueError('unique image element command required')
    command = shlex.split(rows[0]['command'])
    if '--target=x86_64-unknown-aluminos' not in command or '-mno-red-zone' not in command:
        raise ValueError('production x86 flags required')
    obj = output / 'HTMLImageElement.cpp.o'
    command[command.index('-c') + 1] = str(source)
    command[command.index('-o') + 1] = str(obj)
    command += ['-MD', '-MF', str(output / 'dependencies.d')]
    environment = dict(os.environ, LD_LIBRARY_PATH=str(sdk / 'host/usr/lib/aarch64-linux-gnu'))
    with (output / 'compile.log').open('wb') as log:
        subprocess.run(command, cwd=rows[0]['directory'], env=environment,
                       stdout=log, stderr=subprocess.STDOUT, check=True)
    if obj.read_bytes()[16:20] != b'\x01\x00\x3e\x00':
        raise ValueError('x86 relocatable required')
    candidate = output / 'store/image-ownership-x86-01'
    candidate.mkdir(parents=True)
    value = json.loads((parent / 'descriptor.json').read_text())
    for row in value['inputs']:
        if Path(row['name']).name != row['name'] or sha(parent / row['name']) != row['sha256']:
            raise ValueError('native predecessor changed')
        shutil.copyfile(parent / row['name'], candidate / row['name'])
    library = candidate / 'liblagom-web.a'
    before = archive.context.members(library)
    indices = [i for i, row in enumerate(before) if row['name'] == obj.name]
    if len(indices) != 1:
        raise ValueError('unique image element member required')
    index = indices[0]
    replacements = {index: (before[index]['sha256'], obj.read_bytes())}
    library.write_bytes(archive.replace_payloads(library.read_bytes(), replacements))
    subprocess.run([str(sdk / 'host/usr/lib/llvm-19/bin/llvm-ar'), 'sD', str(library)],
                   env=environment, check=True)
    after = archive.context.members(library)
    archive.validate_delta(before, after, replacements)
    evidence = candidate / 'evidence'
    evidence.mkdir()
    shutil.copyfile(parent / 'descriptor.json', evidence / 'parent.json')
    shutil.copyfile(__file__, evidence / 'image_candidate.py')
    shutil.copyfile(ROOT / 'toolchains/cxx/image-request-ownership/prepare.py', evidence / 'prepare.py')
    (evidence / 'command.json').write_text(json.dumps(command, indent=2) + '\n')
    (evidence / 'replacement.json').write_text(json.dumps(dict(index=index,
        old=before[index]['sha256'], new=after[index]['sha256'], source=sha(source)), indent=2) + '\n')
    descriptor = dict(schema=1, id='image-ownership-x86-01', architecture='x86_64',
        accepted=False, parent_sha256=PARENT,
        inputs=[dict(row, sha256=sha(candidate / row['name'])) for row in value['inputs']],
        evidence={str(path.relative_to(candidate)): sha(path) for path in evidence.iterdir()})
    (candidate / 'descriptor.json').write_text(json.dumps(descriptor, indent=2) + '\n')
    print(str(candidate) + '@' + sha(candidate / 'descriptor.json'), flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('parent', 'sdk', 'output'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    build(args.parent.resolve(), args.sdk.resolve(), args.output.absolute())
