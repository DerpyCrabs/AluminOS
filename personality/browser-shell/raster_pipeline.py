"""Build the SDK raster pipeline with memory intrinsics enabled.

Freestanding selects the OS ABI; it must not turn fixed-size vector bit casts
into out-of-line libc calls. Keep every original Skia define and CPU flag.
"""
import ast
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target, sha, load

SOURCE = '6983e5592930cdfca976de5f28ddfe554649e44aca329f56cc2f69a7f0e49f7e'
CONFIG = 'f847f89d19a692090a7820e2aa6749ab97439c0c1e9ca011bcc1b6c14d086cff'
HEADERS = {
    'src/base/SkUtils.h': ('869a5cb7e144f133e19c615ed85f0d43723af713282bcf6eac0ee719ab5c9338', 2),
    'src/opts/SkRasterPipeline_opts.h': ('f2f5979f437e1b9e2d50d42838756cfd638c646ed452a71e177e94e140049ed5', 16),
}

def patch_header(text, count):
    if text.count('    memcpy(') != count:
        raise ValueError('SDK vector-copy helpers changed')
    return text.replace('    memcpy(', '    __builtin_memcpy(')


def driver_flags(text):
    assignments = [node for node in ast.parse(text).body if isinstance(node, ast.Assign)
                   and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name)
                   and node.targets[0].id == 'a']
    if len(assignments) != 1:
        raise ValueError('one SDK compiler argument list required')
    flags = ast.literal_eval(assignments[0].value)
    if not isinstance(flags, list) or not all(isinstance(flag, str) for flag in flags):
        raise ValueError('literal compiler arguments required')
    return flags


def compile_raster(database, output, arch, environment):
    _, browser_flags, _ = load(database, arch)
    compiler, _ = authenticate(browser_flags)
    sdk = compiler.parents[5]
    build = sdk/'build'/f'{arch}-skia-fonts'
    source = sdk/'native-source/skia/src/core/SkOpts.cpp'
    config = build/'obj/core.ninja'
    driver = build/'cxx-driver'
    if sha(source) != SOURCE or sha(config) != CONFIG:
        raise ValueError('raster SDK source/configuration changed')
    flags = driver_flags(driver.read_text())
    target(flags, arch)
    authenticate(flags)
    variables = dict(line.split(' = ', 1) for line in config.read_text().splitlines() if ' = ' in line)
    for key in ('defines', 'include_dirs', 'cflags', 'cflags_cc'):
        flags.extend(shlex.split(variables[key]))
    include = Path(output)/'raster-headers'
    headers = {}
    for name, (digest, count) in HEADERS.items():
        original = sdk/'native-source/skia'/name
        if sha(original) != digest:
            raise ValueError('raster SDK header changed: '+name)
        patched = include/name
        patched.parent.mkdir(parents=True, exist_ok=True)
        patched.write_text(patch_header(original.read_text(), count))
        headers[name] = dict(source=digest, generated=sha(patched))
    flags.insert(1, '-I'+str(include))
    obj = Path(output)/'SkOpts.o'
    command = ['ccache', *flags, '-c', str(source), '-o', str(obj)]
    (Path(output)/'SkOpts-command.json').write_text(json.dumps(command, indent=2)+'\n')
    subprocess.run(command, cwd=build, env=environment, check=True)
    return dict(headers=headers, source=sha(source), config=sha(config), driver=sha(driver), recipe=sha(__file__), object=sha(obj))
