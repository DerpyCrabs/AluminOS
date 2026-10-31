"""Mind-only negative controls; no VM is launched by these tests."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

spec=importlib.util.spec_from_file_location('kvm_block',Path(__file__).with_name('kvm_block.py'))
block=importlib.util.module_from_spec(spec);spec.loader.exec_module(block)

NORMAL='''AluminOS: BLOCK handoff initial-status=0 reset-readback=0 boot1001=unclaimed
AluminOS: BLOCK geometry sectors=128 bytes=512 readonly=false
AluminOS: BLOCK read lba=0 bytes=512 pattern=verified
AluminOS: BLOCK read lba=127 bytes=512 pattern=verified
AluminOS: BLOCK bounds end=rejected overflow=rejected
AluminOS: BLOCK write lba=17 submitted=512 busy=preserved completed=512
AluminOS: BLOCK reread lba=17 bytes=512 pattern=verified
AluminOS: BLOCK PASS
AluminOS: TEST PASS
'''
FAULT='''AluminOS: BLOCK handoff initial-status=0 reset-readback=0 boot1001=unclaimed
AluminOS: BLOCK geometry sectors=128 bytes=512 readonly=true
AluminOS: BLOCK injected-observation kind=short-used actual=513 observed=512 count=1
AluminOS: BLOCK rejected error=Device sticky=true
AluminOS: BLOCK quarantine frames-before=8 frames-after=8 retained=true
AluminOS: BLOCK PASS
AluminOS: TEST PASS
'''


class Evidence(unittest.TestCase):
    def test_wrong_firmware_rejected_before_creating_package(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);fat=root/'invocation/build/x86_64/block/fat';fat.mkdir(parents=True)
            (fat/'launch-contract').write_bytes((block.ROOT/'board/qemu-q35/block-launch-contract.txt').read_bytes())
            (root/'wrong.fd').write_bytes(b'not the original pinned firmware')
            with self.assertRaisesRegex(ValueError,'original pinned block firmware'):
                block.freeze(root/'invocation',root/'package','block',root/'wrong.fd')
            self.assertFalse((root/'package').exists())

    def test_normal_exact_order_and_exclusive_readonly_path(self):
        block.classify(NORMAL,'block')
        readonly=NORMAL.replace('readonly=false','readonly=true').replace('AluminOS: BLOCK write lba=17 submitted=512 busy=preserved completed=512\nAluminOS: BLOCK reread lba=17 bytes=512 pattern=verified','AluminOS: BLOCK readonly write=rejected before-submit')
        block.classify(readonly,'block-ro')
        for bad in (NORMAL.replace('completed=512','completed=0'),NORMAL+'AluminOS: TEST PASS\n',NORMAL.replace('AluminOS: BLOCK read lba=127 bytes=512 pattern=verified\n',''),NORMAL.replace('BLOCK PASS','BLOCK FAIL'),NORMAL+'panicked at driver\n'):
            with self.assertRaises(ValueError):block.classify(bad,'block')
        with self.assertRaises(ValueError):block.classify(NORMAL,'block-ro')
        with self.assertRaises(ValueError):block.classify(readonly,'block')

    def test_fault_needs_actual_dma_identity_sticky_failure_and_retained_frames(self):
        block.classify(FAULT,'block-short-used')
        bad_id=FAULT.replace('kind=short-used actual=513 observed=512','kind=bad-used-id actual=0 observed=1')
        block.classify(bad_id,'block-bad-used-id')
        timeout=FAULT.replace('kind=short-used actual=513 observed=512','kind=timeout actual=1 observed=0').replace('error=Device','error=Timeout')
        block.classify(timeout,'block-timeout')
        for bad in (FAULT.replace('frames-after=8','frames-after=7'),FAULT.replace('actual=513','actual=512'),FAULT.replace('count=1','count=0'),FAULT.replace('count=1','count=100001'),FAULT.replace('sticky=true','sticky=false'),FAULT.replace('retained=true','retained=false'),FAULT+'AluminOS: BLOCK PASS\n'):
            with self.assertRaises(ValueError):block.classify(bad,'block-short-used')
        with self.assertRaises(ValueError):block.classify(FAULT,'block-timeout')

    def test_whole_disk_only_intended_sector_changes(self):
        original=block.initial_bytes()
        block.verify_disk(original,'block-ro')
        for case in ('block-short-used','block-bad-used-id','block-timeout'):block.verify_disk(original,case)
        changed=bytearray(original);changed[17*512:18*512]=bytes((i*13+109)%256 for i in range(512))
        block.verify_disk(changed,'block')
        with self.assertRaises(ValueError):block.verify_disk(original,'block')
        with self.assertRaises(ValueError):block.verify_disk(changed,'block-ro')
        changed[-1]^=1
        with self.assertRaises(ValueError):block.verify_disk(changed,'block')
        with self.assertRaises(ValueError):block.verify_disk(original[:-1],'block-ro')
        with self.assertRaises(ValueError):block.verify_disk(original,'unknown')


if __name__=='__main__':
    block.inputs.x86.require_mind_lane()
    unittest.main()
