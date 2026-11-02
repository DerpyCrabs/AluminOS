"""Update validated build inputs without rewriting unchanged compiler dependencies."""
import hashlib
from pathlib import Path
import shutil
import tempfile


def digest(path):
    with Path(path).open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def prepare(output):
    output = Path(output)
    if output.is_symlink() or (output.exists() and not output.is_dir()):
        raise ValueError('regular build input directory required')
    output.mkdir(parents=True, exist_ok=True)
    output.chmod(0o755)
    for path in output.rglob('*'):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError('nonregular cached input')
        if path.is_dir(): path.chmod(0o755)


def copy(source, destination, expected=None):
    source, destination = Path(source), Path(destination)
    if source.is_symlink() or not source.is_file() or destination.is_symlink():
        raise ValueError('regular input files required')
    if destination.is_file() and source.stat().st_size == destination.stat().st_size and (expected or digest(source)) == digest(destination):
        return
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as stream:
        temporary = Path(stream.name)
    try:
        shutil.copyfile(source, temporary)
        if expected is not None and digest(temporary) != expected:
            raise ValueError(f'copied input changed: {source}')
        temporary.chmod(0o444)
        temporary.replace(destination)
    finally:
        temporary.unlink(missing_ok=True)


def write(path, text):
    path = Path(path)
    data = text.encode()
    if path.is_symlink(): raise ValueError('regular metadata file required')
    if path.is_file() and path.read_bytes() == data: return
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        stream.write(data)
    try:
        temporary.chmod(0o444)
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def tree(source, destination):
    source, destination = Path(source), Path(destination)
    prepare(destination)
    for path in source.rglob('*'):
        target = destination/path.relative_to(source)
        if path.is_symlink(): raise ValueError('regular input tree required')
        if path.is_dir(): target.mkdir(parents=True, exist_ok=True)
        else: copy(path, target)
    for path in sorted(destination.rglob('*'), reverse=True):
        if not (source/path.relative_to(destination)).exists():
            if path.is_dir(): path.rmdir()
            else: path.unlink()
