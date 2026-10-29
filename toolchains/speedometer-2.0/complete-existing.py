#!/usr/bin/env python3
"""Create a new complete fixture from authenticated old assets; never mutate them."""
import argparse
import json
from pathlib import Path
import platform
import shutil
import prepare
import server

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('existing', type=Path)
p.add_argument('destination', type=Path)
p.add_argument('statistics', type=Path, help='Original downloaded bytes; checked against pinned Git blob')
a = p.parse_args()
if platform.node() != 'spark-acb5': p.error('Fixture preparation runs only on spark-3')
root, files = server.authenticate(a.existing)
destination = a.destination.resolve()
destination.mkdir()
shutil.copytree(root, destination/'Speedometer2.0')
shutil.copyfile(root.parent/'files.sha256', destination/'files.sha256')
metadata = json.loads((root.parent/'prepared.json').read_text())
metadata.update(prepare.add_shared(destination, a.statistics.read_bytes()))
metadata.update(root=str(destination/'Speedometer2.0'),
    parent_prepared_sha256=prepare.sha((root.parent/'prepared.json').read_bytes()),
    correction='Serve original shared statistics.js at its unchanged upstream relative URL; workload subtree bytes unchanged. Rebaseline every configuration.')
(destination/'prepared.json').write_text(json.dumps(metadata,indent=2)+'\n')
server.authenticate(destination/'Speedometer2.0')
server.authenticate_shared(destination/'Speedometer2.0')
print(json.dumps(metadata,indent=2))
