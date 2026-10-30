"""Host fixture tests; run on assigned ARM host, never an app service protocol."""
import importlib.util
from pathlib import Path
import unittest
import os,http.client,json,ssl,subprocess,sys,tempfile,time
spec=importlib.util.spec_from_file_location('fixture',Path(__file__).resolve().parents[3]/'xtask/https_fixture.py')
fixture=importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)
class OriginTests(unittest.TestCase):
    def test_dedicated_host_backend_only(self):
        self.assertEqual(fixture.derp_origin('http://127.0.0.1:31983'),31983)
        for origin in ['https://127.0.0.1:31983','http://example.com:31983','http://127.0.0.1:0','http://127.0.0.1:31983/other','http://user@127.0.0.1:31983','http://127.0.0.1:31983?x=1']:
            with self.assertRaises(ValueError,msg=origin): fixture.derp_origin(origin)
@unittest.skipUnless(os.environ.get('DERP_TEST_ORIGIN'),'real dedicated derp backend required')
class StreamingProxyTests(unittest.TestCase):
    def test_live_sse_does_not_block_another_real_backend_response(self):
        root=Path(__file__).resolve().parents[3]
        output=root/'artifacts/derp';output.mkdir(parents=True,exist_ok=True)
        directory=Path(tempfile.mkdtemp(prefix='proxy-stream-',dir=output))/'tls'
        fixture.prepare(directory)
        environment=dict(os.environ,ALUMINOS_DERP_ORIGIN=os.environ['DERP_TEST_ORIGIN'])
        stream=ordinary=None;process=None
        with (directory/'server.log').open('wb') as log:
            try:
                process=subprocess.Popen([sys.executable,str(root/'xtask/https_fixture.py'),'serve_browser',str(directory)],env=environment,stdout=log,stderr=subprocess.STDOUT)
                deadline=time.monotonic()+5
                while not (directory/'ready').exists():
                    if process.poll() is not None:raise RuntimeError('fixture bind/start failed; retained server.log')
                    if time.monotonic()>deadline:raise TimeoutError('fixture readiness')
                    time.sleep(.02)
                context=ssl.create_default_context(cafile=str(directory/'ca.pem'))
                context.check_hostname=False # loopback socket; guest verifies aluminos.test separately
                stream=http.client.HTTPSConnection('127.0.0.1',8443,context=context,timeout=3)
                stream.request('GET','/api/events/stream',headers={'Host':'aluminos.test'})
                response=stream.getresponse();self.assertEqual(response.status,200)
                self.assertEqual(response.getheader('Transfer-Encoding'),'chunked')
                self.assertTrue(response.read(1)) # real stream remains open
                ordinary=http.client.HTTPSConnection('127.0.0.1',8443,context=context,timeout=3)
                ordinary.request('GET','/api/config',headers={'Host':'aluminos.test'})
                answer=ordinary.getresponse();self.assertEqual(answer.status,200)
                self.assertIsInstance(json.loads(answer.read()),dict)
            finally:
                if ordinary:ordinary.close()
                if stream:stream.close()
                if process:
                    process.terminate()
                    try:process.wait(timeout=5)
                    except subprocess.TimeoutExpired:process.kill();process.wait()

if __name__=='__main__': unittest.main()
