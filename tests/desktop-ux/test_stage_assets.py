import tempfile
from pathlib import Path
import unittest
import flow

class StageAssets(unittest.TestCase):
    def test_regular_userflow_does_not_require_browser_workload_documents(self):
        with tempfile.TemporaryDirectory() as root:
            flow.validate_stage_assets(root,'userflow,audio')

    def test_missing_or_wrong_workload_is_rejected_before_boot(self):
        with tempfile.TemporaryDirectory() as root:
            assets=Path(root)/'assets';assets.mkdir()
            for stage,name,script in [('compositor-progress','browser-progress.html','window-progress.js'),
                                       ('window-progress','browser-progress.html','window-progress.js'),
                                       ('menus','context-menu.html','context-menu.js'),
                                       ('css-syntax','css-syntax.html','css-syntax.js'),
                                       ('font-selection','font-selection.html','font-selection.js')]:
                path=assets/name
                path.unlink(missing_ok=True)
                with self.assertRaisesRegex(ValueError,name):flow.validate_stage_assets(root,stage)
                path.write_bytes(b'normal app fallback is not a workload')
                with self.assertRaisesRegex(ValueError,name):flow.validate_stage_assets(root,stage)
                path.write_bytes((flow.HERE/'fixtures/browser.html').read_bytes()+b'<script>'+(flow.HERE/'fixtures'/script).read_bytes()+b'</script>')
                flow.validate_stage_assets(root,stage)
            flow.validate_stage_assets(root,'userflow,audio,menus,compositor-progress')

if __name__=='__main__':unittest.main()
