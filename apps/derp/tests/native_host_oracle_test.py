import importlib.util,unittest
from pathlib import Path
spec=importlib.util.spec_from_file_location('native_host_oracle',Path(__file__).parents[1]/'native_host_oracle.py');oracle=importlib.util.module_from_spec(spec);spec.loader.exec_module(oracle)
class Receipts(unittest.TestCase):
    def test_exact_owned_request_response_and_generation(self):
        line='derp-local admission cpp=71 generation=2 method=POST path=/api/files/edit key=Key { generation: ConnectionGeneration(2), id: 3 }\n';serial=line+'browser-response id=71 headers=200\nbrowser-response id=71 finish=0\n';self.assertEqual(oracle.response(serial,'POST','/api/files/edit')['key'],3)
        for corrupted in [serial.replace('id=71 headers','id=72 headers'),serial.replace('finish=0','finish=6'),serial.replace('headers=200','headers=400')]:self.assertIsNone(oracle.response(corrupted,'POST','/api/files/edit'))
        self.assertIsNone(oracle.response(serial,'POST','/api/files/edit',after=1));self.assertIsNone(oracle.response(serial,'POST','/api/files/edit?lookalike'))
        with self.assertRaisesRegex(ValueError,'generation'):oracle.response(serial.replace('ConnectionGeneration(2)','ConnectionGeneration(1)'),'POST','/api/files/edit')
    def test_feed_requires_same_real_producer_epoch_and_owned_local_stream_headers(self):
        serial='derp-feed subscribe view=3 channel=11 subscription=12\nderp-feed delivery view=3 channel=11 epoch=7 kind=0\nderp-local admission cpp=71 generation=2 method=GET path=/api/events/stream key=Key { generation: ConnectionGeneration(2), id: 3 }\nbrowser-response id=71 headers=200\nderp-feed delivery view=3 channel=11 epoch=7 kind=2\n';self.assertTrue(oracle.feed(serial,3))
        for corrupted in [serial.replace('epoch=7 kind=2','epoch=8 kind=2'),serial.replace('headers=200','headers=400'),serial+'derp-feed delivery view=3 status=8 quarantined\n',serial.replace('method=GET','method=POST')]:self.assertFalse(oracle.feed(corrupted,3))
    def test_exact_key_token_pacing_rejects_unrelated_transitions_and_previous_completion(self):
        serial='Shell input adopted view=4 token=1 key=17 label=0 down=1\nShell input completed view=4 token=1 status=0\n';self.assertEqual(oracle.key_completed(serial,4,'ctrl',True),1);self.assertIsNone(oracle.key_completed(serial,4,'a',True));self.assertIsNone(oracle.key_completed(serial,4,'ctrl',False));self.assertIsNone(oracle.key_completed(serial,3,'ctrl',True));after=len(serial)
        serial+='Shell input adopted view=4 token=2 key=65 label=97 down=1\nShell input completed view=4 token=1 status=0\n';self.assertIsNone(oracle.key_completed(serial,4,'a',True,after=after));serial+='Shell input completed view=4 token=2 status=0\n';self.assertEqual(oracle.key_completed(serial,4,'a',True,after=after),2);self.assertIsNone(oracle.key_completed(serial,4,'a',False,after=after));self.assertIsNone(oracle.key_completed(serial,4,'a',True,after=len(serial)))
        with self.assertRaisesRegex(ValueError,'failed'):oracle.key_completed(serial.replace('token=2 status=0','token=2 status=8'),4,'a',True,after=after)
        space='Shell input adopted view=4 token=3 key=32 label=32 down=0\nShell input completed view=4 token=3 status=0\n';self.assertEqual(oracle.key_completed(space,4,'spc',False),3)
    def test_retirement_requires_ordered_complete_existing_lifecycle(self):
        lines=['Shell retirement cancel view=4','Shell retirement collected view=4','Shell retirement barrier view=4','derp-native closed view=4 result=Ok(())'];self.assertTrue(oracle.retired('\n'.join(lines)+'\n',4))
        for index in range(4):self.assertFalse(oracle.retired('\n'.join(lines[:index]+lines[index+1:])+'\n',4))
        self.assertFalse(oracle.retired('\n'.join(reversed(lines))+'\n',4))
    def test_outside_app_api_and_asset_shortcuts_cannot_qualify(self):
        self.assertTrue(oracle.no_external_api('GET /shell-input host=aluminos.test\nRESPONSE 200\n'))
        for line in ['DERP GET /api/files status=200','GET /api/events/stream host=x','POST /api/files/edit host=x','GET /assets/app.js host=x','GET /desktop host=x']:self.assertFalse(oracle.no_external_api(line))
if __name__=='__main__':unittest.main()
