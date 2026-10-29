#!/usr/bin/env python3
"""Render the retained JSON as a self-contained report visualization."""
import json, math
from pathlib import Path
root=Path(__file__).resolve().parent
load=lambda name:json.loads((root/name).read_text())
stages=[load(f'{s}/results.json') for s in ('baseline','tickless','spin')]
svg=['<svg viewBox="0 0 700 305" role="img" aria-label="p99 timer lateness and remote wake latency in microseconds, logarithmic axis">']
for value in (1,10,100,1000):
 x=125+170*math.log10(value)
 svg.append(f'<path d="M{x} 25 V260" stroke="var(--border)"/><text x="{x}" y="283" text-anchor="middle">{value} µs</text>')
for i,row in enumerate(stages[0]['rows']):
 y=48+i*38;label='Remote wake' if row['kind']=='remote' else str(row['us'])+' µs timer'
 svg.append(f'<text x="0" y="{y+4}">{label}</text>')
 for j,stage in enumerate(stages):
  value=stage['rows'][i]['late-p99']/1000;x=125+170*math.log10(value)
  svg.append(f'<circle cx="{x}" cy="{y+(j-1)*8}" r="4" fill="var(--chart-{j+1})"><title>{stage["stage"]}: {value:.3f} µs</title></circle>')
svg.append('</svg>')
score_rows=[]
for cpus,base in [(1,31.48),(4,30.99)]:
 d=load(f'official{cpus}/evidence.json');score=float(d['score'])
 score_rows.append(f'<tr><td>{cpus} vCPU</td><td>{base:.2f}</td><td><strong>{score:.2f}</strong></td><td>+{(score/base-1)*100:.2f}%</td></tr>')
before=load('diagnostic-before/evidence.json')['trace']['scored-late-ns']/1e9
after=load('diagnostic-after/evidence.json')['trace']['scored-late-ns']/1e9
html='''<!doctype html><html><head><meta charset="utf-8"><title>Deadline measurements</title><style>
body{margin:0;font-family:var(--font-sans);color:var(--foreground)}section{margin:0 0 20px}h3{font-size:16px;margin:0 0 8px}p{font-size:13px;color:var(--muted-foreground);margin:8px 0}.legend{display:flex;gap:18px;flex-wrap:wrap;font-size:12px}.dot{display:inline-block;width:8px;height:8px;border-radius:50%;margin-right:5px}svg{width:100%;height:305px;display:block}svg text{fill:var(--foreground);font-size:12px}table{border-collapse:collapse;width:100%;font-size:14px}th,td{padding:8px;text-align:right;border-bottom:1px solid var(--border)}th:first-child,td:first-child{text-align:left}.bar{height:22px;border-radius:3px;margin:4px 0;background:var(--chart-1)}.bar.after{background:var(--chart-3)}.barlabel{display:flex;justify-content:space-between;font-size:13px}.phase{padding:16px;background:var(--card);border-radius:var(--radius)}
</style></head><body><section><h3>p99 wake latency · 100,000 samples per class</h3><div class="legend"><span><i class="dot" style="background:var(--chart-1)"></i>Original baseline</span><span><i class="dot" style="background:var(--chart-2)"></i>Tickless WFI</span><span><i class="dot" style="background:var(--chart-3)"></i>5 ms spin threshold</span></div>'''+''.join(svg)+'''<p>Logarithmic axis. Timer values are lateness beyond the requested deadline; remote values are enqueue-to-callback latency. Empirical results, not hard bounds.</p></section><section><h3>Official Speedometer · runs/min</h3><table><tr><th>Configuration</th><th>Retained baseline</th><th>Final</th><th>Change</th></tr>'''+''.join(score_rows)+'''</table><p>One final run each, 480 steps. Unchanged official fixture and frontend; no tracing. No artifact promotion.</p></section><section class="phase"><h3>Scored timer lateness · separate diagnostic runs</h3>'''+f'''<div class="barlabel"><span>Before</span><span>{before:,.3f} summed seconds</span></div><div class="bar" style="width:100%"></div><div class="barlabel"><span>After</span><span>{after:,.3f} summed seconds · {(after/before-1)*100:.2f}%</span></div><div class="bar after" style="width:{after/before*100:.4f}%"></div>'''+'''<p>All executor timers intersecting the 480 marked steps. Overlapping timer lateness is summed; this is not elapsed run time or a decomposition of the score.</p></section></body></html>'''
(root/'results.html').write_text(html)
print(root/'results.html')
