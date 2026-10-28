import json,statistics,pathlib
p=pathlib.Path('tests/runtime-performance/allocator/rpmalloc/speedometer01')
a=json.loads(pathlib.Path('tests/runtime-performance/opaque-composition/native01/speedometer-result.json').read_text())
b=json.loads((p/'speedometer-result.json').read_text())
rows=[]
for name in a['measuredValues'][0]['tests']:
 row={'suite':name}
 for label,d in [('mimalloc',a),('rpmalloc',b)]:
  values=[i['tests'][name] for i in d['measuredValues']]
  row[label+'_mean_ms']=statistics.mean(v['total'] for v in values)
  for phase in ['Sync','Async']:row[label+'_'+phase.lower()+'_mean_ms']=statistics.mean(sum(t['tests'][phase] for t in v['tests'].values()) for v in values)
 row['ratio']=row['rpmalloc_mean_ms']/row['mimalloc_mean_ms'];rows.append(row)
report={'baseline':'run.KfdsOn8k','candidate':'run.cWYvAbib','baseline_score':a['resultNumber'],'candidate_score':b['resultNumber'],'limitation':'Single separate runs, no repeatability claim. Same engine archives; OS allocator is the controlled change.','suites':rows}
(p/'comparison.json').write_text(json.dumps(report,indent=2)+'\n')
print(report['baseline_score'],report['candidate_score']);print('\n'.join(f"{r['suite']}: {r['ratio']:.3f}" for r in rows))
