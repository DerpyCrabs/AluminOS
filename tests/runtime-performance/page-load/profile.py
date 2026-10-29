#!/usr/bin/env python3
"""Resolve each native vCPU using its authenticated affinity TID and exact ELF."""
import argparse, importlib.util, json, pathlib, re, subprocess
from visual_timing import PROFILE_WINDOW
p=argparse.ArgumentParser();p.add_argument('measurement',type=pathlib.Path);a=p.parse_args()
m=json.loads(a.measurement.read_text());g=pathlib.Path(m['guest']);invocation=g.parent
assert not m.get('diagnostic_no_profile',False), 'no cycle profile was collected in this diagnostic'
capture=json.loads((g/'perf-command.json').read_text())
if m.get('profile_start_ns') is not None:
    assert capture.get('sample_clock') == 'CLOCK_MONOTONIC', 'Unverified perf clock: do not apply host monotonic window to this capture'
    assert m.get('profile_window') == PROFILE_WINDOW and m.get('profile_clock') == 'CLOCK_MONOTONIC', 'Profile needs actual QMP timestamps, not serial/collector receipt'
    assert m['profile_start_ns'] < m['profile_end_ns']
spec=importlib.util.spec_from_file_location('flat',pathlib.Path(__file__).parents[1]/'pc-profile/analyze.py')
flat=importlib.util.module_from_spec(spec);spec.loader.exec_module(flat)
elfs=list((invocation/'build/aarch64').glob('*/cargo/aarch64-unknown-none/release/aluminos-kernel'))
assert len(elfs)==1, elfs
with (g/'nm.txt').open('w') as f: subprocess.run(['nm','-n','-S','-C',str(elfs[0])],stdout=f,check=True)
with (g/'perf-raw.txt').open('w') as f: subprocess.run(['sudo','-n','perf','report','-D','-i',str(g/'perf-benchmark.data')],stdout=f,stderr=subprocess.PIPE,check=True)
identity=json.loads((g/'affinity.json').read_text())
rows=[]
for cpu in identity['requested']['qmp']['return']:
    full=flat.analyze(g/'perf-raw.txt',g/'nm.txt',None,cpu['thread-id'],4,None,None,0)
    (g/f"profile-full-cpu{cpu['cpu-index']}.json").write_text(json.dumps(full,indent=2)+'\n')
    report=flat.analyze(g/'perf-raw.txt',g/'nm.txt',None,cpu['thread-id'],4,m.get('profile_start_ns'),m.get('profile_end_ns'),0)
    (g/f"profile-cpu{cpu['cpu-index']}.json").write_text(json.dumps(report,indent=2)+'\n')
    network=[]
    for symbol in report['symbols']:
        if re.search(r'(?<![A-Za-z0-9_])(?:aluminos_network|aluminos_http|aluminos_tls|native_http|net_device|rustls|ring|p256|sha2|crypto_bigint|curve25519_dalek|x25519_dalek|chacha20|poly1305|aes|ghash|hmac|hkdf)::|aluminos_virtio::net::', symbol['symbol']):
            network.append(symbol)
    rows.append({'cpu':cpu['cpu-index'],'tid':cpu['thread-id'],'totals':report['totals'], 'network_tls_symbols':network})
(g/'page-load-percpu.json').write_text(json.dumps(rows,indent=2)+'\n')
print(json.dumps([{'cpu':r['cpu'],'samples':r['totals'].get('samples',0),'network_tls_samples':sum(s['samples'] for s in r['network_tls_symbols'])} for r in rows]))
