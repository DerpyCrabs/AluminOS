#!/usr/bin/env python3
import tempfile
import unittest
from pathlib import Path
from analyze import analyze, classify

class ProfileTest(unittest.TestCase):
    def test_idle_and_allocator_names_do_not_claim_unrelated_heap_code(self):
        self.assertEqual(classify(['aluminos_kernel::browser_guest::profile_idle_wait']), 'OS/idle')
        self.assertEqual(classify(['heap_allocate_block_generic']), 'libc/rpmalloc')
        self.assertEqual(classify(['rpaligned_alloc']), 'libc/rpmalloc')
        self.assertEqual(classify(['aluminos_je_malloc']), 'libc/jemalloc')
        self.assertEqual(classify(['aluminos_je_private_je_pages_map']), 'libc/jemalloc')
        self.assertEqual(classify(['heap_unrelated']), 'other')
        self.assertEqual(classify(['aluminos_kernel::browser_guest::pump']), 'OS/Rust')

    def test_alias_bounds_context_and_weight(self):
        with tempfile.TemporaryDirectory() as tmp:
            raw, nm = Path(tmp)/'raw', Path(tmp)/'nm'
            nm.write_text('1000 0010 T memcpy\n1000 T copy_alias\n1010 T unsized_label\n2000 0010 T JS::run()\n')
            def sample(time, misc, ip, period, tid=12):
                return f'{time} 0x20 [0x30]: PERF_RECORD_SAMPLE(IP, {hex(misc)}): 11/{tid}: {hex(ip)} period: {period} addr: 0\n'
            raw.write_text('5 '+sample(1,4,0x1000,1)+'5 '+sample(2,4,0x100f,900)+sample(3,4,0x1010,100)+sample(4,2,0x2000,5000)+sample(5,4,0x2000,5000,13))
            r=analyze(raw,nm,pid=11,tid=12)
            self.assertEqual(r['totals']['samples'],3)
            self.assertEqual(r['totals']['period'],1001)
            self.assertEqual(r['cpus'],{'5':2,'unrecorded':1})
            self.assertEqual(r['totals']['unknown_samples'],1)
            self.assertEqual(len(r['symbols']),1)
            self.assertEqual(r['symbols'][0]['samples'],2)
            self.assertEqual(r['symbols'][0]['period'],901)
            self.assertIn('copy_alias',r['symbols'][0]['aliases'])
            self.assertEqual(analyze(raw,nm,pid=11,tid=12,start=2,end=3)['totals']['period'],900)

if __name__=='__main__': unittest.main()
