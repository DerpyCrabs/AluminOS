#!/usr/bin/env python3
"""Finite Spark-only tests, mutation reds and production x86 compilation. No VM."""
import socket,subprocess,re
from pathlib import Path
root=Path(__file__).resolve().parents[2]
assert socket.gethostname() in ('spark-a862','spark-acb5')
assert '/AluminOS-runs/browser-services-' in str(root)
evidence=root/'tests/browser-services/evidence';evidence.mkdir(exist_ok=True)
def run(name,args,ok=True):
    p=subprocess.run(args,cwd=root,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
    (evidence/name).write_bytes(p.stdout)
    assert (p.returncode==0)==ok,p.stdout.decode()[-6000:]
    if not ok: assert b'test result: FAILED' in p.stdout
cargo=[str(Path.home()/'.cargo/bin/cargo'),'+nightly-2026-10-26','test','--manifest-path','tests/browser-services/Cargo.toml','-j8']
source=root/'personality/browser-services/src/lib.rs';original=source.read_text()
mutations={
    'red-swizzle.log': ('&[s[2],s[1],s[0],s[3]]','&[s[0],s[1],s[2],s[3]]'),
    'red-identity.log': ('if cpp<=self.last','if cpp<self.last'),
    'red-terminal-map.log': ('if terminal {self.active.remove(index);}', 'if false && terminal {self.active.remove(index);}'),
    'red-release.log': ('unsafe {release(frame.owner)};', 'if false {unsafe {release(frame.owner)}};'),
    'red-wait-cap.log': ('deadline_ms.unwrap_or(cap).min(cap)', 'deadline_ms.unwrap_or(u64::MAX).min(u64::MAX)'),
}
try:
    for name,(before,after) in mutations.items():
        pattern=r'\s*'.join(re.escape(c) for c in before if not c.isspace())
        changed,count=re.subn(pattern,lambda _:after,original,count=1)
        assert count==1,before
        source.write_text(changed);run(name,cargo,False)
finally:source.write_text(original)
run('green.log',cargo)
run('x86-c-abi.log',['clang','--target=x86_64-unknown-none','-ffreestanding','-c','tests/browser-services/abi.c','-o','/tmp/browser-services-abi.o'])
run('compile-driver.log',['python3','tests/browser-services/compile-spark.py'])
print('8 unit tests, 5 semantic mutation reds, C ABI and concrete x86 object passed')
