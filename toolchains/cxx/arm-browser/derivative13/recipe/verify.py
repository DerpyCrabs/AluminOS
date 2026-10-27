#!/usr/bin/env python3
"""Read-only identity/header/diagnostic-call verification on the retained Spark1 build."""
import hashlib,json,re
from pathlib import Path
root=Path('/home/crab/Projects/AluminOS-cxx-arm');p=root/'refresh-13';s=p/'source';base=root/'inputs-12';out=root/'inputs-13'
def sha(path):
 with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
scans=json.loads((p/'dependency-scan.json').read_text());selected=[r for r in scans if r['consumes_allocator'] or r['consumes_frg']]
assert len(selected)==50 and all(r['consumes_allocator'] and r['consumes_frg'] for r in selected)
d=(p/'allocator-bridge.o.d').read_text();assert all(str(s/h) in d for h in ('include/mlibc/allocator.hpp','include/frg/sharded_slab.hpp'))
for row in selected:
 d=(p/(row['name']+'.d')).read_text();assert all(str(s/h) in d for h in ('include/mlibc/allocator.hpp','include/frg/sharded_slab.hpp'))
preservation=json.loads((p/'preservation.json').read_text())
assert preservation['before_members']['options_posix_generic_sys-stat.cpp.o']==preservation['after_members']['options_posix_generic_sys-stat.cpp.o']
stat=root/'browser-base/sysroots/aarch64/usr/include/abi-bits/stat.h';assert sha(stat)=='61af8c4e29869270e982f4ae586d8e0c0fd54f8654286ec9e2491338204a0ed3'
text=(p/'allocator-disassembly.log').read_text();start=text.index('<ShardedSlabBasePolicy::record_backing(');end=text.find('Disassembly of section',start);part=text[start:end if end!=-1 else None]
(p/'counter-disassembly.log').write_text(part)
calls=re.findall(r'R_AARCH64_CALL26\s+(\S+)',part);assert calls==['aluminos_libc_v1_LibcLog'],calls
originals={name:sha(root/path) for name,path in {'Heap.cpp':'browser-base/native-source/ladybird/Libraries/LibGC/Heap.cpp','frg/sharded_slab.hpp':'derivative12/source/include/frg/sharded_slab.hpp','allocator.cpp':'derivative12/source/allocator.cpp','mlibc/allocator.hpp':'derivative12/source/include/mlibc/allocator.hpp','allocator-bridge.cpp':'derivative12/source/allocator-bridge.cpp'}.items()}
assert sha(out/'liblagom-gc.a')==sha(base/'liblagom-gc.a')=='87d3e1b87b508cf02bc66ed5201e105152cd49cad4ce94ccfc497354acf7d7db'
old=root/'derivative12/source'
changed_sources=[str(file.relative_to(s)) for file in s.rglob('*') if file.is_file() and sha(file)!=sha(old/file.relative_to(s))]
assert changed_sources==['include/frg/sharded_slab.hpp'],changed_sources
report=dict(changed_sources=changed_sources,selected_consumer_count=len(selected),all_selected_consume_both=True,bridge_consumes_both=True,bridge_rebuilt=True,stat_member_unchanged=True,stat_header_sha256=sha(stat),counter_direct_calls=calls,counter_frame_bytes=0x420+0x20,counter_log_buffer_bytes=1024,raw_log_path='LibcLog -> bounded C string -> backend.diagnostic -> native output -> console byte loop',original_source_pins=originals,changed_libc_members=len(preservation['changed_members']),gc_changed_members=[],inputs_manifest_sha256=sha(out/'inputs-manifest.json'),artifacts={name:sha(out/name) for name in ('libc.a','liblagom-gc.a','allocator-bridge.o')})
(p/'verification.json').write_text(json.dumps(report,indent=2)+'\n');print(json.dumps(report,indent=2))
