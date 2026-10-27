#!/usr/bin/env python3
"""Add read-only QMP observations to an isolated existing diagnostic harness."""
from pathlib import Path
import socket
import sys

assert socket.gethostname().split('.')[0] == 'spark-a862'
p=Path(sys.argv[1])/'xtask/src/qmp.rs'
s=p.read_text()
s=s.replace('    input_ack: Option<String>,','    input_ack: Option<String>,\n    input_paths: Vec<String>,\n    fatal_rsp: Option<String>,')
s=s.replace('// Read-only HMP result is retained in the raw QMP transcript.', '''// Read-only device state remains in the raw transcript.
                if id=="diagnostic-registers-0" {
                    self.input_paths=value["return"].as_array().ok_or_else(||io::Error::other("missing virtio inventory"))?.iter()
                        .filter(|v|v["name"].as_str().is_some_and(|n|n.contains("input")))
                        .map(|v|v["path"].as_str().map(str::to_owned).ok_or_else(||io::Error::other("missing virtio path")))
                        .collect::<io::Result<Vec<_>>>()?;
                    if self.input_paths.len()!=2 {return Err(io::Error::other("expected two real virtio inputs"));}
                }
                if id=="diagnostic-registers-6" {
                    let registers=value["return"].as_str().ok_or_else(||io::Error::other("missing register text"))?;
                    if registers.contains("RIP=ffffffff80001861") && registers.contains("HLT=1") {
                        let rsp=registers.split("RSP=").nth(1).and_then(|s|s.get(..16)).filter(|s|s.bytes().all(|b|b.is_ascii_hexdigit())).ok_or_else(||io::Error::other("missing fatal RSP"))?;
                        self.fatal_rsp=Some(rsp.to_owned());
                    }
                }
                if id=="diagnostic-registers-7" && self.fatal_rsp.is_some() {
                    return Err(io::Error::other("diagnostic confirmed fatal halt; actual fault stack retained"));
                }''')
s=s.replace('let mut register_samples = 16u64;', 'let mut register_samples = 0u64;')
s=s.replace('register_samples < 16','register_samples < 13')
s=s.replace('Duration::from_secs(60 + register_samples * 15)',
            'Duration::from_secs(if register_samples<8 {110+register_samples*2}else{200+(register_samples-8)*2})')
old='''                    Protocol::send(connection, &mut log, &json!({
                        "execute":"human-monitor-command",
                        "arguments":{"command-line":"info registers"}, "id":id
                    }))?;'''
new='''                    let sample=register_samples;
                    let command=if sample==0 {json!({"execute":"x-query-virtio","id":id})}
                    else if sample==7 && protocol.fatal_rsp.is_some() {json!({"execute":"human-monitor-command","arguments":{"command-line":format!("x /48gx 0x{}",protocol.fatal_rsp.as_ref().unwrap())},"id":id})}
                    else if sample==1||sample==7 {json!({"execute":"query-mice","id":id})}
                    else if sample==6||sample==12 {json!({"execute":"human-monitor-command","arguments":{"command-line":"info registers"},"id":id})}
                    else {
                        let n=if sample<7 {sample-2}else{sample-8};
                        let path=&protocol.input_paths[(n/2) as usize];
                        if n%2==0 {json!({"execute":"x-query-virtio-status","arguments":{"path":path},"id":id})}
                        else {json!({"execute":"x-query-virtio-queue-status","arguments":{"path":path,"queue":0},"id":id})}
                    };
                    Protocol::send(connection, &mut log, &command)?;'''
assert s.count(old)==1
s=s.replace(old,new)
p.chmod(0o644);p.write_text(s)
