"""Reuse an OpenSSL configuration in this build directory while its inputs match."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


def configure(source, config, arguments):
    source, config = Path(source).resolve(), Path(config).resolve()
    command = ['perl', str(source / 'Configure'), '--config=' + str(config), *arguments]
    # Configure consumes these scripts, templates and build descriptions. C/header
    # changes remain the responsibility of OpenSSL's ordinary make dependencies.
    inputs = {source / 'Configure', source / 'configdata.pm.in', config}
    inputs.update(source.glob('VERSION*'))
    inputs.update(source.rglob('build.info'))
    for directory in ('Configurations', 'util/perl'):
        inputs.update(path for path in (source / directory).rglob('*') if path.is_file())
    if os.environ.get('OPENSSL_LOCAL_CONFIG_DIR'):
        inputs.update(path for path in Path(os.environ['OPENSSL_LOCAL_CONFIG_DIR']).rglob('*')
                      if path.is_file())
    recipe = json.dumps({
        'command': command,
        'environment': {name: os.environ.get(name) for name in (
            'CC', 'AR', 'RANLIB', 'CFLAGS', 'CPPFLAGS', 'LDFLAGS',
            'OPENSSL_LOCAL_CONFIG_DIR', 'PERL5LIB', 'PERL5OPT')},
        'inputs': {str(path): hashlib.sha256(path.read_bytes()).hexdigest()
                   for path in sorted(inputs)},
    }, sort_keys=True) + '\n'
    stamp = Path('.aluminos-configure.json')
    if (Path('Makefile').is_file() and Path('configdata.pm').is_file()
            and stamp.is_file() and stamp.read_text() == recipe):
        return
    # A failed reconfiguration must not leave an earlier recipe reusable.
    stamp.unlink(missing_ok=True)
    subprocess.run(command, check=True)
    stamp.write_text(recipe)


if __name__ == '__main__':
    configure(sys.argv[1], sys.argv[2], sys.argv[3:])
