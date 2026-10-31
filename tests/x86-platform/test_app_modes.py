"""Mind-only fixture/admission controls; no guest or backend execution."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec=importlib.util.spec_from_file_location('app_modes',Path(__file__).with_name('app_modes.py'))
app=importlib.util.module_from_spec(spec);spec.loader.exec_module(app)


class Admission(unittest.TestCase):
    def test_only_fresh_root_listing_success_is_accepted(self):
        good='DERP GET /api/files?virtual_browser=true&dir=&offset=0 status=200\n'
        self.assertTrue(app.root_listing(good))
        for bad in (good.replace('status=200','status=404'),good.replace('GET','POST'),good.replace('dir=&','dir=Source&'),good.replace('offset=0','offset=100'),good.replace('virtual_browser=true','virtual_browser=false'),good.replace('/api/files?','/api/files-other?')):
            self.assertFalse(app.root_listing(bad))

    def test_fixture_hashes_command_root_and_asset_set_are_enforced(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);assets=root/'dist/client/assets';assets.mkdir(parents=True)
            (assets/'desktop-ux.html').write_text('independent unused browser fixture')
            (root/'backend').write_bytes(b'fixture backend')
            (root/'dist/client/index.html').write_text('real app placeholder for host control only')
            (root/'library/Source').mkdir(parents=True);(root/'library/Source/payload.txt').write_text('data')
            config={'port':32500,'mediaDirs':[{'path':str(root/'library'),'name':'Media','editableFolders':['Source','CopyTarget','MoveTarget','arm-notes.txt']}],'dataPath':str(root/'state')}
            (root/'config.json').write_text(json.dumps(config))
            row={'origin':'http://127.0.0.1:32500','cwd':str(root),'command':[str(root/'backend'),'--production','--config-path',str(root/'config.json')],
                 'backend':{'sha256':app.kvm.sha(root/'backend')},'frontend':{'index.html':app.kvm.sha(root/'dist/client/index.html')},'standalone_browser':app.kvm.sha(assets/'desktop-ux.html'),
                 'library':{'Source/payload.txt':app.kvm.sha(root/'library/Source/payload.txt')}}
            def save(): (root/'inputs.json').write_text(json.dumps(row))
            save();app.fixture_inputs(root)
            original=row['command'];row['command']=['other-backend'];save()
            with self.assertRaises(ValueError):app.fixture_inputs(root)
            row['command']=original;save()
            (assets/'unexpected.js').write_text('extra')
            with self.assertRaises(ValueError):app.fixture_inputs(root)
            (assets/'unexpected.js').unlink()
            original_bytes=(root/'backend').read_bytes();(root/'backend').write_bytes(b'changed')
            with self.assertRaises(ValueError):app.fixture_inputs(root)
            (root/'backend').write_bytes(original_bytes)
            (root/'backend').rename(root/'outside-backend');(root/'backend').symlink_to(root/'outside-backend')
            with self.assertRaises(ValueError):app.fixture_inputs(root)
            (root/'backend').unlink();(root/'outside-backend').rename(root/'backend')
            config['mediaDirs'][0]['path']='/outside';(root/'config.json').write_text(json.dumps(config))
            with self.assertRaises(ValueError):app.fixture_inputs(root)


if __name__=='__main__':
    app.kvm.x86.require_mind_lane()
    unittest.main()
