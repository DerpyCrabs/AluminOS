"""Instrument only a disposable diagnostic QMP pump, without pausing the CPU."""
from pathlib import Path
import sys
p=Path(sys.argv[1])/'xtask/src/qmp.rs'
s=p.read_text()
s=s.replace('if id == "display-quit" {','if id.starts_with("diagnostic-registers-") {\n                // Read-only HMP result is retained in the raw QMP transcript.\n            } else if id == "display-quit" {',1)
s=s.replace('    let mut shots = 0u64;', '    let mut register_samples = 0u64;\n    let mut shots = 0u64;',1)
needle='''                protocol.pump(connection, &mut log)?;
            }
            if let Some(status) = child.try_wait()? {'''
assert s.count(needle)==1
s=s.replace(needle,'''                protocol.pump(connection, &mut log)?;
                if protocol.stage == 3 && protocol.pending.is_none()
                    && register_samples < 8
                    && started.elapsed() >= Duration::from_secs(60 + register_samples * 15)
                {
                    let id = format!("diagnostic-registers-{register_samples}");
                    protocol.pending = Some(id.clone());
                    Protocol::send(connection, &mut log, &json!({
                        "execute":"human-monitor-command",
                        "arguments":{"command-line":"info registers"}, "id":id
                    }))?;
                    register_samples += 1;
                }
            }
            if let Some(status) = child.try_wait()? {''',1)
p.write_text(s)
