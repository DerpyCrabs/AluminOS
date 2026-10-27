#!/usr/bin/env python3
"""Focused remote negative controls; restore exact bytes even on failure."""
from pathlib import Path
import os,socket,subprocess
root=Path(__file__).resolve().parents[2]
assert socket.gethostname()=='spark-a862'
assert str(root)=='/home/crab/Projects/AluminOS-runs/net-adapter-0046/source'
os.chdir(root);os.environ['CARGO_BUILD_JOBS']='8'
cargo=str(Path.home()/'.cargo/bin/cargo')
base=[cargo,'+nightly-2026-10-26']
def run(args,name):
    r=subprocess.run(base+args,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
    (root.parent/name).write_text(r.stdout)
    return r
p=root/'kernel/src/input_handoff.rs';before=p.read_bytes()
try:
    s=before.decode();old='DeviceKind::Network => 0x1041';assert old in s
    p.write_text(s.replace(old,'DeviceKind::Network => 0x1052',1))
    r=run(['test','--offline','-p','aluminos-platform-tests','--test','net_handoff','network_handoff_uses_network_kind','-j','8'],'kind-red.log')
    assert r.returncode and 'FAILED' in r.stdout,r.stdout
finally:p.write_bytes(before)
r=run(['test','--offline','-p','aluminos-platform-tests','--test','net_handoff','network_handoff_uses_network_kind','-j','8'],'kind-green.log')
assert r.returncode==0,r.stdout
p=root/'kernel/src/main.rs';before=p.read_bytes()
try:
    s=before.decode()
    # Only change the signature of the retained pointer; the real function stays
    # claim_network. No proof is forged or capture route changed.
    marker='static NETWORK_HANDOFF:';i=s.index(marker)
    s=s[:i]+s[i:].replace('&boot_launch::VerifiedNetworkHandoff','&boot_launch::VerifiedInputHandoff',1)
    p.write_text(s)
    r=run(['rustc','-Zbuild-std=core,alloc','-Zbuild-std-features=','--offline','-p','aluminos-kernel','--bin','aluminos-kernel','--release','--target','x86_64-unknown-none','--features','test-input','-j','8'],'proof-type-red.log')
    assert r.returncode and 'E0308' in r.stdout and 'claim_network' in r.stdout and 'VerifiedInputHandoff' in r.stdout,r.stdout
finally:p.write_bytes(before)
print('Wrong network identity rejected by model; input proof rejected by native compiler; originals restored.')
