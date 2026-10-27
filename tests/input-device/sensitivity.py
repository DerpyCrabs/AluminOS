#!/usr/bin/env python3
"""Bounded negative controls on Spark3; restore originals even on failure."""
import os, pathlib, socket, subprocess
root=pathlib.Path(__file__).resolve().parents[2]
assert socket.gethostname()=='spark-acb5' and str(root).startswith('/tmp/aluminos-input-adapter-')
os.chdir(root);os.environ['CARGO_BUILD_JOBS']='8'
cargo=str(pathlib.Path.home()/'.cargo/bin/cargo')
out=root/'tests/input-device/evidence'
for path,old,new,target,test,name in [
    ('kernel/src/input_device.rs','u64::from(read(offset + 2)?) << 16','u64::from(read(offset + 2)?) << 8','input_adapter','ordered_halves_preserve_little_endian_u32','halves'),
    ('kernel/src/pci_device.rs','command | 0x404','command | 0x400','input_admission','bus_master_requires_real_command_readback','bus-master'),
]:
    p=root/path;s=p.read_text();assert old in s
    command=[cargo,'test','--offline','-j8','-p','aluminos-platform-tests','--test',target,test]
    try:
        p.write_text(s.replace(old,new))
        result=subprocess.run(command,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
        (out/(name+'-red.log')).write_text(result.stdout)
        assert result.returncode and 'FAILED' in result.stdout, result.stdout
    finally: p.write_text(s)
    result=subprocess.run(command,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
    (out/(name+'-green.log')).write_text(result.stdout)
    assert result.returncode==0,result.stdout
    print(name+' red/green PASS',flush=True)
