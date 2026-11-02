"""CSS syntax reuse must preserve independent document ownership and CSSOM."""
import json
from pathlib import Path
import time
from window_progress import name_hash

def prepare(source, output):
    import flow
    source, output = Path(source).resolve(), Path(output).resolve()
    record = flow.prepare_backend(source/'backend', source/'dist/client', output, 32500)
    document = output/'dist/client/assets/css-syntax.html'
    document.write_text((Path(__file__).parent/'fixtures/browser.html').read_text()+'<script>'+(Path(__file__).parent/'fixtures/css-syntax.js').read_text()+'</script>')
    record['frontend']['assets/css-syntax.html'] = flow.oracle.file_digest(document)
    (output/'inputs.json').write_text(json.dumps(record, indent=2)+'\n')

def run(flow):
    view = flow.browser('https://aluminos.test/assets/css-syntax.html')['view']
    checkpoint = flow.trace.collect(force=True)
    flow.key('f6')
    deadline = time.monotonic()+20
    passed, failed = map(name_hash, ('aluminos.css-syntax.pass', 'aluminos.css-syntax.fail'))
    while True:
        flow.trace.collect(force=True)
        marks = [e for e in flow.trace.events if e['sequence']>checkpoint and e['view']==view
                 and e['kind']=='user-mark' and e['operation'] in (passed,failed)]
        if marks: break
        if time.monotonic()>deadline: raise AssertionError('CSS syntax regression timed out')
        time.sleep(.01)
    result = {'passed':marks[0]['operation']==passed,'view':view,'checks':['CSSOM mutation','relative URL','source replacement','eviction','closed documents','quirks document']}
    (flow.out/'css-syntax.json').write_text(json.dumps(result,indent=2)+'\n')
    flow.snapshot('css-syntax-result', immediate=True)
    if not result['passed']: raise AssertionError('CSS syntax regression failed')
    flow.close(view)
    return result
