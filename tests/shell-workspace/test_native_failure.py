"""Execute extracted production wait(): native diagnostics precede owned cleanup."""
import ast
import json
from pathlib import Path
import sys
import tempfile
import textwrap
import types
import unittest

HELPER=Path(__file__).resolve().parents[2]/'scripts/test-shell-workspace.py'
if '--helper' in sys.argv:
    index=sys.argv.index('--helper');HELPER=Path(sys.argv[index+1]);del sys.argv[index:index+2]
SOURCE=HELPER.read_text()
WAIT=next(node for node in ast.walk(ast.parse(SOURCE)) if isinstance(node,ast.FunctionDef) and node.name=='wait')
CODE=compile(textwrap.dedent(ast.get_source_segment(SOURCE,WAIT)),str(HELPER)+':wait','exec')

class NativeFailure(unittest.TestCase):
    def environment(self,out,marker='',post=False,diagnostic_throws=False):
        events=[];state={'captured':False,'diagnosed':False};stages={}
        def text():
            if state['diagnosed']:return 'later diagnostic serial'
            return 'original native '+marker if marker and (not post or state['captured']) else 'ready'
        def capture(name):events.append('capture');state['captured']=True;return ('actual-frame',)
        def diagnose(name):
            events.append('diagnose');state['diagnosed']=True
            if diagnostic_throws:raise OSError('retained transport failure')
        times=iter([0,2])
        clock=types.SimpleNamespace(monotonic=lambda:next(times),sleep=lambda _:events.append('sleep'))
        scope=dict(out=out,json=json,text=text,capture=capture,diagnose=diagnose,stages=stages,time=clock,options=types.SimpleNamespace(alt_tab_controls=False))
        exec(CODE,scope)
        return scope,events,stages

    def test_each_pre_and_post_marker_diagnoses_before_original_raise(self):
        for marker in ('TEST FAIL','VERIFICATION FAILED'):
            for post in (False,True):
                for throws in (False,True):
                    with self.subTest(marker=marker,post=post,throws=throws),tempfile.TemporaryDirectory()as temporary:
                        out=Path(temporary);scope,events,_=self.environment(out,marker,post,throws)
                        def predicate(*args):events.append('predicate');return True
                        with self.assertRaises(RuntimeError)as caught:scope['wait']('startup',predicate,1)
                        self.assertEqual(str(caught.exception),'original native '+marker)
                        self.assertEqual(events,['capture','diagnose']if post else['diagnose'])
                        self.assertNotIn('predicate',events);self.assertNotIn('sleep',events)
                        if throws:
                            record=json.loads((out/'native-failure-diagnostics.jsonl').read_text())
                            self.assertEqual(record['native_error'],str(caught.exception))
                            self.assertIn('retained transport failure',record['diagnostic_error'])
                        else:self.assertFalse((out/'native-failure-diagnostics.jsonl').exists())

    def test_positive_keeps_actual_capture_serial_and_dictionary_result(self):
        with tempfile.TemporaryDirectory()as temporary:
            scope,events,stages=self.environment(Path(temporary))
            def predicate(frame,serial):
                events.append('predicate');self.assertEqual(frame,('actual-frame',));self.assertEqual(serial,'ready');return {'proof':'fresh'}
            result=scope['wait']('ready',predicate,1)
            self.assertEqual(events,['capture','predicate']);self.assertEqual(result,{'proof':'fresh','capture':'ready-0.ppm','serial_end':5})
            self.assertEqual(json.loads((Path(temporary)/'stages.json').read_text()),stages)

    def test_timeout_keeps_existing_diagnostic_then_timeout(self):
        with tempfile.TemporaryDirectory()as temporary:
            scope,events,_=self.environment(Path(temporary))
            def predicate(*args):events.append('predicate');return False
            with self.assertRaisesRegex(TimeoutError,'timeout'):scope['wait']('timeout',predicate,1)
            self.assertEqual(events,['capture','predicate','diagnose'])

if __name__=='__main__':unittest.main()
