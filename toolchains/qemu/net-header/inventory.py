"""Content inventory (including symlink destinations), no source mutation."""
import hashlib, json, pathlib, sys
root = pathlib.Path(sys.argv[1])
manifest = {}
for p in sorted(root.rglob('*')):
    if p.is_symlink():
        manifest[str(p.relative_to(root))] = {'symlink': str(p.readlink())}
    elif p.is_file():
        h = hashlib.sha256()
        with p.open('rb') as f:
            for block in iter(lambda: f.read(1024 * 1024), b''):
                h.update(block)
        manifest[str(p.relative_to(root))] = h.hexdigest()
pathlib.Path(sys.argv[2]).write_text(json.dumps(manifest, sort_keys=True, indent=2) + '\n')
