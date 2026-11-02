"""Generic font families must resolve identically in native DOM and canvas."""
import json
from pathlib import Path
import time
import oracle
from window_progress import name_hash

def prepare(source, output):
    import flow
    source, output = Path(source).resolve(), Path(output).resolve()
    record = flow.prepare_backend(source/'backend', source/'dist/client', output, 32500)
    document = output/'dist/client/assets/font-selection.html'
    document.write_text((Path(__file__).parent/'fixtures/browser.html').read_text()+'<script>'+(Path(__file__).parent/'fixtures/font-selection.js').read_text()+'</script>')
    record['frontend']['assets/font-selection.html'] = flow.oracle.file_digest(document)
    (output/'inputs.json').write_text(json.dumps(record, indent=2)+'\n')

def run(flow):
    view = flow.browser('https://aluminos.test/assets/font-selection.html')['view']
    checkpoint = flow.trace.collect(force=True)
    flow.key('f6')
    deadline = time.monotonic()+20
    passed, failed = map(name_hash, ('aluminos.font-selection.pass', 'aluminos.font-selection.fail'))
    while True:
        flow.trace.collect(force=True)
        marks = [e for e in flow.trace.events if e['sequence']>checkpoint and e['view']==view
                 and e['kind']=='user-mark' and e['operation'] in (passed,failed)]
        if marks: break
        if time.monotonic()>deadline: raise AssertionError('Font selection regression timed out')
        time.sleep(.01)
    result = {'passed':marks[0]['operation']==passed,'view':view,'checks':['eight generic families','DOM and canvas metrics','normal/bold/italic','Latin and Cyrillic','proportional and monospaced widths']}
    (flow.out/'font-selection.json').write_text(json.dumps(result,indent=2)+'\n')
    color=bytes((30,160,80) if result['passed'] else (180,50,70))
    def rendered(frame,serial,requests):
        pixels=oracle.region_bytes(frame,flow.body(view))
        return pixels.count(color)>100 and pixels.count(bytes((238,238,238)))>5000
    flow.wait('font-selection-result',rendered,timeout=10)
    if not result['passed']: raise AssertionError('Font selection regression failed')
    flow.close(view)
    return result
