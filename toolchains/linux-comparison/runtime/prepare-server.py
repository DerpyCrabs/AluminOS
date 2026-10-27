#!/usr/bin/env python3
"""Run on Spark3: retain and serve the identical authenticated benchmark fixture."""
import hashlib,json,pathlib,shutil,subprocess,os
r=pathlib.Path('/home/crab/Projects/AluminOS-linux-comparison')
prior=pathlib.Path('/home/crab/Projects/AluminOS-runs/run.vyFjD4ys/target/xtask/logs/run-1793106290699180695-1358240/aarch64-browser-speedometer-1793106321346727133-1358240/https')
out=r/'runtime'
out.mkdir(exist_ok=True)
tls=out/'https';tls.mkdir(exist_ok=True)
for n in ('ca.pem','server.pem','server.key'):
 shutil.copyfile(prior/n,tls/n)
 os.chmod(tls/n,0o600 if n.endswith('.key') else 0o644)
subprocess.run(['openssl','verify','-CAfile',str(tls/'ca.pem'),'-verify_hostname','aluminos.test',str(tls/'server.pem')],check=True)
source=pathlib.Path('/home/crab/Projects/AluminOS-runs/run.vyFjD4ys/toolchains/speedometer-2.0/server.py')
shutil.copyfile(source,out/'server.py')
assets='/home/crab/Projects/AluminOS-runs/speedometer-2.0-67c14ad5/Speedometer2.0'
(out/'fixture.json').write_text(json.dumps({'url':'https://aluminos.test/speedometer/','assets':assets,'source_run':'run.vyFjD4ys','server_sha256':hashlib.sha256(source.read_bytes()).hexdigest(),'certificate_sha256':hashlib.sha256((tls/'server.pem').read_bytes()).hexdigest(),'route':'guest hosts aluminos.test=10.0.2.2; guest OUTPUT tcp443 DNAT to10.0.2.2:8443'},indent=2)+'\n')
logs=out/'server-logs';logs.mkdir(exist_ok=False)
with (out/'server-console.log').open('w') as f:
 p=subprocess.Popen(['python3',str(out/'server.py'),assets,str(tls),str(logs)],stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
(out/'server.pid').write_text(str(p.pid)+'\n')
print(p.pid)
