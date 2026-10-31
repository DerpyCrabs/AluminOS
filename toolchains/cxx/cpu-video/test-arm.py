#!/usr/bin/env python3
"""ARM-host controls using the pinned Skia matrix objects, not a model matrix."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import resource
import shutil
import subprocess

PARENT = 'd9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sdk', type=Path)
    parser.add_argument('parent', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    assert platform.machine() == 'aarch64', 'run controls on ARM'
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    parent = args.parent.resolve(strict=True)
    assert sha(parent / 'descriptor.json') == PARENT
    descriptor = json.loads((parent / 'descriptor.json').read_text())
    archive = parent / 'libskia-raster-fonts.a'
    record = next(r for r in descriptor['archives'] if r['name'] == archive.name)
    assert sha(archive) == record['sha256']
    sdk = args.sdk.resolve(strict=True)
    output = args.output.resolve()
    assert not output.exists() and not output.is_relative_to(parent) and not output.is_relative_to(sdk)
    output.mkdir(parents=True)
    source = Path(__file__).resolve().parent
    recipe = output / 'recipe'
    shutil.copytree(source, recipe)
    members = ['libskia.SkColorMatrix.o', 'core.SkYUVMath.o']
    for name in members:
        data = subprocess.check_output(['ar', 'p', str(archive), name])
        (output / name).write_bytes(data)
    compiler = '/usr/bin/g++'
    command = [compiler, '-std=c++20', '-O2', '-ffunction-sections', '-fdata-sections',
               '-I' + str(sdk / 'work/native-source/skia'),
               str(recipe / 'test-presentation.cpp'), *[str(output / n) for n in members],
               '-Wl,--gc-sections', '-o', str(output / 'test-presentation')]

    def run(label, should_pass):
        with (output / (label + '-compile.log')).open('w') as log:
            subprocess.run(command, cwd=output, stdout=log, stderr=subprocess.STDOUT, check=True)
        with (output / (label + '-run.log')).open('w') as log:
            result = subprocess.run([str(output / 'test-presentation')], cwd=output, stdout=log, stderr=subprocess.STDOUT)
        assert (result.returncode == 0) == should_pass, (label, result.returncode)
        return result.returncode

    header = recipe / 'CPUPresentation.h'
    original = header.read_text()
    results = {'positive': run('positive', True)}
    mutations = {
        'chroma-siting': ('x * 0.5f - 0.25f', 'x * 0.5f'),
        'row-stride': ('static_cast<size_t>(y) * plane.row_bytes', 'static_cast<size_t>(y) * plane.width'),
        'unorm16': ('return value / 65535.0f;', 'return value / 255.0f;'),
        'chroma-order': ('row[1] * uu + row[2] * vv', 'row[1] * vv + row[2] * uu'),
    }
    for label, (old, new) in mutations.items():
        assert original.count(old) == 1
        header.write_text(original.replace(old, new))
        results[label] = run(label, False)
    header.write_text(original)
    results['restored'] = run('restored', True)
    assert sha(archive) == record['sha256'] and sha(parent / 'descriptor.json') == PARENT
    report = dict(parent_descriptor_sha256=PARENT, skia_archive_sha256=record['sha256'],
                  matrix_members={n: sha(output / n) for n in members}, command=command,
                  compiler_sha256=sha(Path(compiler)), results=results,
                  recipe={p.name: sha(p) for p in source.iterdir() if p.is_file()},
                  actual_browser_rendering=False, accepted=False)
    (output / 'result.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(results))


if __name__ == '__main__':
    main()
