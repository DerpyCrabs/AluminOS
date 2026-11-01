import importlib.util,unittest
from pathlib import Path
spec=importlib.util.spec_from_file_location('native_host_oracle',Path(__file__).parents[1]/'native_host_oracle.py');oracle=importlib.util.module_from_spec(spec);spec.loader.exec_module(oracle)
shell_spec=importlib.util.spec_from_file_location('native_popup_shell',Path(__file__).resolve().parents[3]/'scripts/shell_oracle.py');shell=importlib.util.module_from_spec(shell_spec);shell_spec.loader.exec_module(shell)
class Receipts(unittest.TestCase):
    def test_file_workflow_keys_match_actual_native_source_values(self):
        for code,key,label in [('f2',113,0),('ret',13,0),('alt',18,0),('up',38,0),('dot',0,46),('minus',0,45)]:
            for down in (False,True):
                serial=f'Shell input adopted view=13 token=78 key={key} label={label} down={int(down)}\nShell input completed view=13 token=78 status=0\n'
                self.assertEqual(oracle.key_completed(serial,13,code,down),78)
                for changed in [serial.replace('view=13','view=14'),serial.replace('label='+str(label),'label=999'),serial.replace('token=78 status','token=79 status')]:self.assertIsNone(oracle.key_completed(changed,13,code,down))
                self.assertIsNone(oracle.key_completed(serial,13,code,down,after=len(serial)))
        # Punctuation is scalar text in current browser_key, not VK_PERIOD/ASCII.
        self.assertIsNone(oracle.key_completed('Shell input adopted view=13 token=78 key=110 label=46 down=1\nShell input completed view=13 token=78 status=0\n',13,'dot',True))
    def test_exact_owned_request_response_and_generation(self):
        line='derp-local admission cpp=71 generation=2 method=POST path=/api/files/edit key=Key { generation: ConnectionGeneration(2), id: 3 }\n';serial=line+'derp-local dispatch cpp=71 generation=2 key=3 headers=200\nderp-local dispatch cpp=71 generation=2 key=3 finish=0\n';self.assertEqual(oracle.response(serial,'POST','/api/files/edit')['key'],3)
        for corrupted in [serial.replace('cpp=71 generation=2 key=3 headers','cpp=72 generation=2 key=3 headers'),serial.replace('finish=0','finish=6'),serial.replace('headers=200','headers=400')]:self.assertIsNone(oracle.response(corrupted,'POST','/api/files/edit'))
        self.assertIsNone(oracle.response(serial.replace('generation=2 key=3 headers','generation=3 key=3 headers'),'POST','/api/files/edit'));self.assertIsNone(oracle.response(serial.replace('key=3 finish','key=4 finish'),'POST','/api/files/edit'));self.assertIsNone(oracle.response(serial,'POST','/api/files/edit',after=1));self.assertIsNone(oracle.response(serial,'POST','/api/files/edit?lookalike'))
        with self.assertRaisesRegex(ValueError,'generation'):oracle.response(serial.replace('ConnectionGeneration(2)','ConnectionGeneration(1)'),'POST','/api/files/edit')
    def test_primary_entry_logs_and_unordered_local_finish_cannot_qualify_embedded_callback(self):
        admission='derp-local admission cpp=71 generation=2 method=POST path=/api/files/edit key=Key { generation: ConnectionGeneration(2), id: 3 }\n';primary='browser-response id=71 headers=200\nbrowser-response id=71 finish=0\n';self.assertIsNone(oracle.response(admission+primary,'POST','/api/files/edit'));local='derp-local dispatch cpp=71 generation=2 key=3 finish=0\nderp-local dispatch cpp=71 generation=2 key=3 headers=200\n';self.assertIsNone(oracle.response(admission+local,'POST','/api/files/edit'))
    def test_feed_requires_real_producer_lease_current_subscription_and_owned_stream_headers(self):
        serial='derp-feed subscribe view=3 channel=11 subscription=12\nderp-feed delivery view=3 channel=11 epoch=7 kind=0\nderp-local admission cpp=71 generation=2 method=GET path=/api/events/stream key=Key { generation: ConnectionGeneration(2), id: 3 }\nderp-local dispatch cpp=71 generation=2 key=3 headers=200\nderp-feed delivery view=3 channel=11 epoch=12 kind=2\n';self.assertTrue(oracle.feed(serial,3))
        for corrupted in [serial.replace('epoch=12 kind=2','epoch=7 kind=2'),serial.replace('headers=200','headers=400'),serial+'derp-feed delivery view=3 status=8 quarantined\n',serial.replace('method=GET','method=POST')]:self.assertFalse(oracle.feed(corrupted,3))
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
class PopupQueue(unittest.TestCase):
    def frame(self):
        pixels=bytearray(1024*768*3)
        for x,y,color in [(650,53,(10,20,30)),(14,53,(30,40,50)),(0,0,(90,80,70))]:pixels[(y*1024+x)*3:(y*1024+x)*3+3]=bytes(color)
        return 1024,768,bytes(pixels)
    def regions(self,regions):return 'shell-regions count='+str(len(regions))+'\n'+''.join(f'shell-region x={x} y={y} width={w} height={h}\n'for x,y,w,h in regions)
    def proof(self,frame,regions):
        value,count=shell.fingerprint(frame[2],frame[0],frame[1],regions);return f'shell-overlay view=2 source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions!r}\n'
    def test_stale_server_cannot_qualify_queued_launcher_before_region_and_raster(self):
        frame=self.frame();server=[(650,53,360,376)];launcher=[(14,53,340,594)];serial=self.regions(server)+self.proof(frame,server);anchor=len(serial);queued=serial+'physical launcher click queued\n'
        self.assertTrue(shell.match_overlay(*frame,queued,popup=True),'original generic predicate accepts the prior Server popup')
        self.assertFalse(oracle.popup_ready(frame,queued,'launcher',anchor,shell));ready=queued+self.regions(launcher)+self.proof(frame,launcher);self.assertTrue(oracle.popup_ready(frame,ready,'launcher',anchor,shell))
        self.assertFalse(oracle.popup_ready(frame,ready,'server',anchor,shell))
    def test_missing_fresh_wrong_native_region_and_changed_raster_reject(self):
        frame=self.frame();launcher=[(14,53,340,594)];server=[(650,53,360,376)];old=self.regions(launcher);anchor=len(old)
        self.assertFalse(oracle.popup_ready(frame,old+self.proof(frame,launcher),'launcher',anchor,shell))
        self.assertFalse(oracle.popup_ready(frame,self.regions(server)+self.proof(frame,launcher),'launcher',0,shell))
        good=self.regions(launcher)+self.proof(frame,launcher);changed=bytearray(frame[2]);changed[(53*1024+14)*3]^=1;self.assertFalse(oracle.popup_ready((1024,768,bytes(changed)),good,'launcher',0,shell))
        self.assertFalse(oracle.popup_ready(frame,good+'shell-regions count=4\nshell-region x=14 y=53 width=340 height=594\n','launcher',0,shell),'partial latest region batch cannot reuse earlier ownership')
    def test_latest_overlay_only_and_fresh_dismissal_not_historical_popup(self):
        frame=self.frame();server=[(650,53,360,376)];launcher=[(14,53,340,594)];header=[(0,0,1024,40)];serial=self.regions(server)+self.proof(frame,server);anchor=len(serial)
        changed=bytearray(frame[2]);changed[(53*1024+14)*3]^=1;other=(1024,768,bytes(changed));queued=serial+self.regions(launcher)+self.proof(other,launcher)
        self.assertTrue(shell.match_overlay(*frame,queued,popup=True));self.assertFalse(oracle.popup_ready(frame,queued,'launcher',anchor,shell))
        self.assertFalse(oracle.popup_ready(frame,serial+'Escape queued\n',None,anchor,shell));closed=serial+self.regions(header)+self.proof(frame,header);self.assertTrue(oracle.popup_ready(frame,closed,None,anchor,shell));self.assertFalse(oracle.popup_ready(frame,self.regions([])+self.proof(frame,header),None,0,shell),'a missing native panel owner cannot qualify dismissal')
    def test_same_geometry_selection_retains_open_region_but_needs_fresh_overlay(self):
        frame=self.frame();server=[(650,53,360,376)];opened=self.regions(server)+self.proof(frame,server);select=len(opened)
        self.assertFalse(oracle.popup_ready(frame,opened,'server',0,shell,overlay_after=select))
        self.assertTrue(oracle.popup_ready(frame,opened+self.proof(frame,server),'server',0,shell,overlay_after=select))
if __name__=='__main__':unittest.main()
