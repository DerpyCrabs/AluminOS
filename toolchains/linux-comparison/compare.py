#!/usr/bin/env python3
"""Analyze two retained genuine completed Speedometer2.0 results, never invent data."""
import hashlib,html,json,math,pathlib,statistics,sys
paths=list(map(pathlib.Path,sys.argv[1:3]));out=pathlib.Path(sys.argv[3]);out.mkdir(exist_ok=True)
results=[json.loads(p.read_bytes()) for p in paths]
keys=('query','viewportWidth','viewportHeight','devicePixelRatio','iterationCount','stepCount','finishedTestCount','suitesCount','displayUnit')
for r in results:
 assert r['version']=='2.0' and r['url']=='https://aluminos.test/speedometer/'
 assert r['summaryClass']=='selected' and len(r['measuredValues'])==10
 assert r['observations']['finishedTestCount']==480
for key in keys:assert results[0]['observations'][key]==results[1]['observations'][key],key
scores=[[v['score'] for v in r['measuredValues']] for r in results]
assert all(math.isfinite(s) and s>0 for values in scores for s in values)
means=list(map(statistics.mean,scores));ratio=means[1]/means[0]
suites=list(results[0]['measuredValues'][0]['tests'])
assert len(suites)==16
rows=[]
for suite in suites:
 ms=[statistics.mean(v['tests'][suite]['total'] for v in r['measuredValues']) for r in results]
 rows.append({'suite':suite,'aluminos_mean_ms':ms[0],'linux_mean_ms':ms[1],'aluminos_over_linux_time':ms[0]/ms[1]})
summary={'version':'2.0','source_sha256':[hashlib.sha256(p.read_bytes()).hexdigest() for p in paths], 'reported_scores':[r['resultNumber'] for r in results], 'mean_scores':means,'iteration_scores':scores,'sample_standard_deviation':list(map(statistics.stdev,scores)),'linux_over_aluminos_score':ratio,'matched_observations':results[0]['observations'],'suite_times':rows,'scope':'Engine-matched platform-stack comparison, not an isolated kernel-only measurement.'}
(out/'comparison.json').write_text(json.dumps(summary,indent=2)+'\n')
text=f'''# ARM Linux and AluminOS: Speedometer 2.0

Both are actual ARM/KVM guest runs of the pinned official workload, default 10 iterations/16 suites/480 steps, 1 vCPU and 960×668 content viewport at DPR 1.

| Platform | Official runs/min | Mean of retained iterations | Sample standard deviation |
|---|---:|---:|---:|
'''
for name,r,mean,values in zip(('AluminOS','Ubuntu ARM64'),results,means,scores):text+=f'| {name} | {r["resultNumber"]} | {mean:.6f} | {statistics.stdev(values):.6f} |\n'
text+=f'\nLinux/AluminOS score ratio: **{ratio:.3f}×** (higher score is faster). AluminOS used 2 GiB; Linux used 8 GiB as requested after its 2 GiB run was OOM-killed. These are two completed runs, each containing ten iterations; no broader repeatability claim is made.\n\nThis compares the platform stacks. Linux uses Qt, native processes, glibc/libstdc++, and a software virtio display; AluminOS uses its native frontend, cooperative runtime, mlibc/libc++ and ramfb. AluminOS mapping/GC/allocator diagnostics were enabled. Same engine revision/compiler/O3/CPU painting does not isolate kernel cost. The Linux fixture also queues excess connections behind the same four workers; the original native fixture closed excess admissions. Both logs contain 30 Inferno `_unmounted` exceptions, and the optional shared `/resources/statistics.js` asset was not served, leaving the official confidence field empty. These are completed official runs with retained original timings, not clean compatibility passes or an isolated kernel measurement. See build/runtime provenance for exact patches, dependencies and flags.\n\n## Per-suite mean elapsed time\n\nTimes are original official suite totals averaged across the ten retained iterations. Ratio above1 means AluminOS took longer.\n\n| Suite | AluminOS ms | Linux ms | AluminOS/Linux time |\n|---|---:|---:|---:|\n'
for row in rows:text+=f'| {row["suite"]} | {row["aluminos_mean_ms"]:.2f} | {row["linux_mean_ms"]:.2f} | {row["aluminos_over_linux_time"]:.3f}× |\n'
text+='\n## Iteration scores\n\n| Iteration | AluminOS | Linux |\n|---|---:|---:|\n'
for i,(a,b) in enumerate(zip(*scores),1):text+=f'| {i} | {a:.6f} | {b:.6f} |\n'
(out/'README.md').write_text(text)
ceiling=math.ceil(max(max(v) for v in scores)*1.1)
svg=['<svg viewBox="0 0 680 220" role="img" aria-label="Official score for each of ten benchmark iterations">']
for value in (0,ceiling/2,ceiling):
 y=185-value/ceiling*155
 svg.append(f'<line x1="40" y1="{y}" x2="660" y2="{y}" stroke="var(--border)"/><text x="4" y="{y+4}" fill="var(--muted-foreground)" font-size="12">{value:g}</text>')
for index,values in enumerate(scores):
 points=' '.join(f'{40+i*620/9},{185-v/ceiling*155}' for i,v in enumerate(values))
 svg.append(f'<polyline points="{points}" fill="none" stroke="var(--chart-{index+1})" stroke-width="3"/>')
for i in range(10):svg.append(f'<text x="{40+i*620/9}" y="207" text-anchor="middle" fill="var(--muted-foreground)" font-size="12">{i+1}</text>')
svg.append('</svg>')
bars=''
for i,(name,r,mean) in enumerate(zip(('AluminOS','Ubuntu ARM64'),results,means)):
 bars+=f'<div class="row"><span>{name}</span><div class="track"><div style="width:{mean/max(means)*100:.4f}%;background:var(--chart-{i+1})"></div></div><strong>{html.escape(r["resultNumber"])}</strong></div>'
page='''<!doctype html><html><head><meta charset="utf-8"><style>body{margin:0;color:var(--foreground);font-family:var(--font-sans)}.row{display:grid;grid-template-columns:120px 1fr 70px;gap:12px;align-items:center;margin:14px 0}.track{height:24px;background:var(--secondary);border-radius:var(--radius);overflow:hidden}.track div{height:24px}strong{text-align:right}p{color:var(--muted-foreground);font-size:13px;line-height:1.5}svg{display:block;width:100%;height:220px}.legend{display:flex;gap:24px;font-size:13px}.legend span:first-child{color:var(--chart-1)}.legend span:last-child{color:var(--chart-2)}</style></head><body>'''
page+='<p>Speedometer 2.0 · runs/minute · higher is faster</p>'+bars+'<p>All ten official iteration scores</p><div class="legend"><span>AluminOS</span><span>Ubuntu ARM64</span></div>'+''.join(svg)
page+='<p>ARM/KVM: 1 CPU; AluminOS: 2 GiB; Linux: 8 GiB; viewport 960×668, CPU painting. Engine-matched platform stacks; frontend, libc, process model, display device, serving admission and diagnostic overhead differ. Both runs emitted the same Inferno errors; this is a diagnostic baseline.</p></body></html>'
(out/'comparison.html').write_text(page)
print(json.dumps({'reported_scores':summary['reported_scores'],'linux_over_aluminos':ratio,'output':str(out)}))
