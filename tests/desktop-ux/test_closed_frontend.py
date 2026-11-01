"""Closed build-map conversion controls; no build, backend process or guest."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import closed_frontend as closed


class ClosedFrontend(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory();self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name);self.assets=self.root/'client';self.assets.mkdir()
        for name in ['index.html']+[f'assets/{n}.js' for n in range(65)]:
            path=self.assets/name;path.parent.mkdir(exist_ok=True);path.write_text(name)
        self.manifest=self.root/'provenance.json'
        self.map={'dist/client/'+name:value for name,value in closed.inventory(self.assets).items()}
        self.write()
    def write(self):self.manifest.write_text(json.dumps({'assets':self.map}))
    def admit(self):return closed.admit(self.assets,self.manifest,closed.digest(self.manifest),66)
    def test_exact_66_build_map_loses_only_required_prefix(self):
        self.assertEqual(self.admit(),closed.inventory(self.assets))
    def test_64_is_not_66_even_when_actual_matches_map(self):
        for n in range(2):
            name=f'assets/{n}.js';(self.assets/name).unlink();del self.map['dist/client/'+name]
        self.write()
        with self.assertRaisesRegex(ValueError,'count'):self.admit()
    def test_missing_extra_and_changed_bytes_reject(self):
        path=self.assets/'assets/0.js';original=path.read_bytes()
        for operation in ['missing','extra','changed']:
            with self.subTest(operation=operation):
                if operation=='missing':path.unlink()
                elif operation=='extra':(self.assets/'extra.js').write_text('extra')
                else:path.write_text('changed')
                with self.assertRaisesRegex(ValueError,'bytes/set'):self.admit()
                path.write_bytes(original)
                if (self.assets/'extra.js').exists():(self.assets/'extra.js').unlink()
    def test_wrong_provenance_pin_rejects_before_output(self):
        with self.assertRaisesRegex(ValueError,'provenance'):
            closed.admit(self.assets,self.manifest,'0'*64,66)
    def test_prefix_traversal_absolute_and_duplicate_normalization_reject(self):
        original=dict(self.map)
        for name in ['assets/0.js','dist/client/../escape','dist/client//absolute','dist/client/a/./b','dist/client/a\\b']:
            self.map=dict(original);value=self.map.pop('dist/client/assets/0.js');self.map[name]=value;self.write()
            with self.subTest(name=name),self.assertRaises(ValueError):self.admit()
    def test_linked_asset_and_linked_root_reject(self):
        path=self.assets/'assets/0.js';path.unlink();path.symlink_to(self.assets/'index.html')
        with self.assertRaisesRegex(ValueError,'nonregular'):self.admit()
        link=self.root/'linked';link.symlink_to(self.assets,target_is_directory=True)
        with self.assertRaisesRegex(ValueError,'root'):closed.inventory(link)
    def test_standalone_collision_rejects_before_prepare(self):
        value=self.map.pop('dist/client/assets/0.js');self.map['dist/client/assets/desktop-ux.html']=value;self.write()
        with patch.object(closed.flow,'prepare_backend') as prepare:
            with self.assertRaisesRegex(ValueError,'collision'):
                closed.prepare(None,self.assets,self.manifest,closed.digest(self.manifest),66,self.root/'out',32500)
            prepare.assert_not_called()
    def test_existing_fixture_transformation_checks_all_served_bytes(self):
        output=self.root/'out';output.mkdir();target=output/'dist/client'
        import shutil
        shutil.copytree(self.assets,target);(target/'assets/desktop-ux.html').write_text('ordinary')
        record={'frontend':self.admit(),'standalone_browser':closed.digest(target/'assets/desktop-ux.html')}
        (output/'inputs.json').write_text(json.dumps(record))
        with patch.object(closed.flow,'prepare_backend',return_value=record):
            receipt=closed.prepare(None,self.assets,self.manifest,closed.digest(self.manifest),66,output,32500)
            self.assertEqual(receipt['served_asset_count'],67);self.assertFalse(receipt['runtime_accepted'])
            (target/'extra.js').write_text('wrong')
            with self.assertRaisesRegex(ValueError,'prepared'):
                closed.prepare(None,self.assets,self.manifest,closed.digest(self.manifest),66,output,32500)


if __name__=='__main__':unittest.main()
