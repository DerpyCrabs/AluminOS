#!/usr/bin/env python3
import itertools,json,re,sys
from pathlib import Path
p=Path(sys.argv[1] if len(sys.argv)>1 else 'samples.txt')
lines=p.read_text().splitlines()
rows=[{k:int(v) for k,v in re.findall(r'(\w+)=(\d+)',line)} for line in lines if ' SAMPLE ' in line]
expected=list(itertools.product((1,16,128,512),range(2),range(2),range(2),range(3)))
actual=[tuple(row[k] for k in ('mib','burst','inside','mode','repeat')) for row in rows]
assert actual==expected,(len(rows),len(expected))
assert all(r['pairs']==1024 and r['ns']>0 for r in rows)
assert lines[0]=='AluminOS-libc-working-set BEGIN pairs=1024'
assert lines[-1]=='AluminOS-libc-working-set PASS cells=32 checksum=14311496671761433851'
assert len(lines)==98
print('PASS 32 cells, 96 ordered samples, 1024 pairs/sample, exact native checksum 14311496671761433851')
medians={}
for mib,burst,inside,mode in itertools.product((1,16,128,512),range(2),range(2),range(2)):
    ns=sorted(r['ns']/r['pairs'] for r in rows if (r['mib'],r['burst'],r['inside'],r['mode'])==(mib,burst,inside,mode))
    medians[f'{mib}/{burst}/{inside}/{mode}']=ns[1]
print(json.dumps(medians,indent=2))
