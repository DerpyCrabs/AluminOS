"""Apply overlapping patches to pristine archive files, publishing only changes."""
from pathlib import Path, PurePosixPath
import json
import subprocess
import tarfile
import tempfile


def apply_patches(archive, tree, patches):
    paths = set()
    for patch in patches:
        for line in patch.read_text().splitlines():
            if not line.startswith('+++ b/'):
                continue
            name = line[6:].split('\t')[0]
            relative = PurePosixPath(name)
            if relative.is_absolute() or '..' in relative.parts:
                raise ValueError('Invalid patch path')
            paths.add(name)
    marker = tree / '.aluminos-patch-paths.json'
    previous = set(json.loads(marker.read_text())) if marker.exists() else set()
    for name in previous:
        relative = PurePosixPath(name)
        if relative.is_absolute() or '..' in relative.parts:
            raise ValueError('Invalid previous patch path')
    restore = paths | previous
    removed = set()
    with tempfile.TemporaryDirectory(dir=tree.parent) as directory:
        staging = Path(directory)
        with tarfile.open(archive) as source:
            prefix = source.getmembers()[0].name.split('/')[0] + '/'
            for name in sorted(restore):
                try:
                    member = source.getmember(prefix + name)
                except KeyError:
                    if name not in paths:
                        removed.add(name) # A removed patch used to create this file.
                    continue  # A current patch may create a new file.
                if not member.isfile():
                    raise ValueError('Patch input is not a regular file')
                destination = staging / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(source.extractfile(member).read())
        for patch in patches:
            result = subprocess.run(['patch', '--batch', '--force', '--fuzz=0', '-p1',
                '-i', str(patch.resolve()), '--forward'], cwd=staging,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if result.returncode:
                print(result.stdout.decode(errors='replace'), end='')
                result.check_returncode()
        # No partial source updates when a patch fails.
        for name in sorted(restore - removed):
            content = (staging / name).read_bytes()
            destination = tree / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            if not destination.exists() or destination.read_bytes() != content:
                destination.write_bytes(content)
        for name in removed:
            (tree / name).unlink(missing_ok=True)
        marker.write_text(json.dumps(sorted(paths)) + '\n')
