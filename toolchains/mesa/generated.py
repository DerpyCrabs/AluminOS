"""Publish generator outputs without invalidating unchanged build dependencies."""
from pathlib import Path
import subprocess
import tempfile


def write_changed(path, content):
    if not path.exists() or path.read_bytes() != content:
        path.write_bytes(content)


def generate_files(command, outputs, **kwargs):
    outputs = [Path(path) for path in outputs]
    if not outputs or len({p.name for p in outputs}) != len(outputs):
        raise ValueError('generator outputs require distinct basenames')
    with tempfile.TemporaryDirectory(dir=outputs[0].parent) as temporary:
        replacements = {str(p): str(Path(temporary) / p.name) for p in outputs}
        command = list(map(str, command))
        if any(command.count(path) != 1 for path in replacements):
            raise ValueError('each generator output must be one explicit argument')
        subprocess.run([replacements.get(arg, arg) for arg in command], check=True, **kwargs)
        # Read every output first: a missing output must not publish a partial set.
        contents = [(p, Path(replacements[str(p)]).read_bytes()) for p in outputs]
        for path, content in contents:
            write_changed(path, content)
