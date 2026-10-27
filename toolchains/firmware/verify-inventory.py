#!/usr/bin/env python3
"""Inspect parser output from actual CODE, not build-tree module presence.
Usage: verify-inventory.py OFFICIAL_FFS NEW_FFS BEFORE_MANIFEST AFTER_MANIFEST
"""
from collections import Counter
import json
from pathlib import Path
import re
import sys

old, new = (Path(p).read_text() for p in sys.argv[1:3])
before, after = (json.loads(Path(p).read_text()) for p in sys.argv[3:5])
net_guid = 'a92cdb4b-82f1-4e0b-a516-8a655d371524'
padding_guid = 'ffffffff-ffff-ffff-ffff-ffffffffffff'
def names(text):
    return Counter(re.findall(r'^\s+Name: (.+)$', text, re.M))
def guids(text):
    return Counter(g for g in re.findall(r'File \d+: ([0-9a-f-]{36})', text) if g != padding_guid)
a, b = names(old), names(new)
assert len(a) > 100 and len(b) > 100, 'Incomplete firmware parse'
assert a-b == Counter({'VirtioNetDxe': 1}) and not b-a
assert guids(old)-guids(new) == Counter({net_guid: 1}) and not guids(new)-guids(old)
assert net_guid not in new.lower()
assert not any('virtioinput' in n.lower() or 'smm' in n.lower() or 'csm' in n.lower() for n in b)
assert {'VirtioPciDeviceDxe','Virtio10','VirtioBlkDxe','VirtioScsiDxe','VirtioRngDxe','VirtioSerialDxe','VirtioFsDxe','VirtioGpuDxe'} <= b.keys()
assert before.keys() == after.keys()
delta = [p for p in before if before[p] != after[p]]
assert delta == ['OvmfPkg/OvmfPkgX64.fdf'], delta
print(json.dumps({'official_named_modules':sum(a.values()),'variant_named_modules':sum(b.values()),
    'removed_names':list((a-b).elements()),'removed_nonpadding_guids':list((guids(old)-guids(new)).elements()),
    'added_names':list((b-a).elements()),'source_delta':delta,'virtio_modules':sorted(n for n in b if n.startswith('Virtio'))}, indent=2))
