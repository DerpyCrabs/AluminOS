"""Exercise real Fetch caching, bypass and replacement in the owned browser."""
import json
import os
from pathlib import Path
import time
from window_progress import name_hash

def prepare(source,output):
    import flow
    source,output=Path(source),Path(output)
    record=flow.prepare_backend(source/'backend',source/'dist/client',output,32500)
    document=output/'dist/client/assets/cache-check.html'
    document.write_text((Path(__file__).parent/'fixtures/browser.html').read_text()+'<script>'+(Path(__file__).parent/'fixtures/cache/requests.js').read_text()+'</script>')
    value=output/'dist/client/assets/cache-value.txt';value.write_text('A')
    # Real Last-Modified freshness, served by the normal backend. This file is
    # deliberately mutated during the test, with every transition in its report.
    stamp=time.time()-10*86400;os.utime(value,(stamp,stamp))
    for path in (document,value):record['frontend'][str(path.relative_to(output/'dist/client'))]=flow.oracle.file_digest(path)
    (output/'inputs.json').write_text(json.dumps(record,indent=2)+'\n')

def run(flow):
    view=flow.browser('https://aluminos.test/assets/cache-check.html')['view']
    value=flow.library.parent/'dist/client/assets/cache-value.txt'
    original=value.read_bytes();stamp=value.stat().st_mtime
    results=[]
    try:
        for step,expected_requests in enumerate((1,0,1,0,1,0,1,0)):
            if step in (1,6):
                value.write_text('B' if step==1 else 'C');os.utime(value,(stamp,stamp))
            checkpoint=flow.trace.collect(force=True);offset=len(flow.s.requests())
            flow.key('f6');deadline=time.monotonic()+10
            passed=name_hash(f'aluminos.cache.{step}.pass');failed=name_hash(f'aluminos.cache.{step}.fail')
            while True:
                flow.trace.collect(force=True)
                marks=[e for e in flow.trace.events if e['sequence']>checkpoint and e['view']==view and e['kind']=='user-mark' and e['operation'] in (passed,failed)]
                if marks:break
                if time.monotonic()>deadline:raise AssertionError(f'cache step {step} timed out')
                time.sleep(.01)
            requests=flow.s.requests()[offset:].count('GET /assets/cache-value.txt status=200')
            results.append(dict(step=step,origin=value.read_text(),requests=requests,expected_requests=expected_requests,passed=marks[0]['operation']==passed and requests==expected_requests))
            if not results[-1]['passed']:raise AssertionError(f'cache step {step}: {results[-1]}')
        flow.snapshot('cache-checked',immediate=True)
    finally:
        (flow.out/'http-cache.json').write_text(json.dumps(results,indent=2)+'\n')
        value.write_bytes(original);os.utime(value,(stamp,stamp))
    flow.close(view)
    return results
