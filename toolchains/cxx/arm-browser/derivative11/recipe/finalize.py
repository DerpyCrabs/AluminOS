#!/usr/bin/env python3
"""Metadata-only finalization; copied historical provenance must not mislabel11."""
import hashlib,json,sys
from pathlib import Path
p=Path(sys.argv[1]).resolve()
def sha(path):
 with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(p/'libc.a')=='4aa3e2bb9ffa23ecc36de31479eecf90d07a53d556c6e38eb0846d5cf794abbd'
assert sha(p/'allocator-bridge.o')=='12395c72a2cd8e239f0c838db86ff8bec5348372d7cbc744bd3cdc5c0c233f82'
p.chmod(0o755)
if (p/'provenance.json').exists():
 old=(p/'provenance.json').read_bytes();(p/'inputs10-provenance.json').write_bytes(old);(p/'inputs10-provenance.json').chmod(0o444)
 (p/'provenance.json').chmod(0o644)
(p/'provenance.json').write_text(json.dumps(dict(architecture='aarch64',derivative=11,manifest_sha256=sha(p/'inputs-manifest.json'),libc_sha256=sha(p/'libc.a'),allocator_bridge_sha256=sha(p/'allocator-bridge.o'),base='inputs-10',runtime_header_sha256='e520ee14c95fc07d3e5dd937964fd18134eae093b501e2b1ae043e08ae3176e2',execution_claim=False),indent=2)+'\n')
(p/'provenance.json').chmod(0o444);p.chmod(0o555)
