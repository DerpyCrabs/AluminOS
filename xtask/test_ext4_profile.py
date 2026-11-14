# SPDX-License-Identifier: MIT
import json
from pathlib import Path
import tempfile
import unittest
import ext4_profile as p


class Profile(unittest.TestCase):
    def test_large_browser_memory_proof_keeps_explicit_bounds(self):
        from verify_guest import load
        verify=load('memory-takeover').verify
        text='AluminOS: OWNED-MEMORY roots=1 tables=4206 leaves=2145514 page-size=4096\nAluminOS: ACPI reread checksum=ok\nAluminOS: BROWSER entry-result=0 startup=ready\n'
        verify('x86_64',text,browser=True,large_browser=True)
        with self.assertRaises(AssertionError):verify('x86_64',text,browser=True)
        with self.assertRaises(AssertionError):verify('x86_64',text,large_browser=True)
        with self.assertRaises(AssertionError):verify('aarch64',text,browser=True,large_browser=True)
        for bad in (text.replace('4206','8193'),text.replace('roots=1','roots=2'),text.replace('AluminOS: ACPI reread checksum=ok\n',''),text+text):
            with self.assertRaises(AssertionError):verify('x86_64',bad,browser=True,large_browser=True)

    def test_request_binds_nonce_phase_and_both_cookies(self):
        nonce='a'*32
        path='/ext4-profile/result?phase=read&value='+nonce
        cookies=['client_token='+nonce+'; server_token='+nonce]
        expected=p.accept(path,['aluminos.test'],cookies,nonce,'read')
        for bad_path,hosts,values in [(path,['other.test'],cookies),(path.replace('read','write'),['aluminos.test'],cookies),
                (path+'&phase=read',['aluminos.test'],cookies),(path,['aluminos.test'],[]),
                (path,['aluminos.test'],['client_token='+nonce]),(path,['aluminos.test'],[cookies[0]+'; client_token='+nonce])]:
            with self.assertRaises(ValueError):p.accept(bad_path,hosts,values,nonce,'read')
        self.assertEqual(p.accept(path,['aluminos.test'],[cookies[0]+'; unrelated=x'],nonce,'read'),expected)
        with tempfile.TemporaryDirectory() as directory:
            result=Path(directory)/'result.json';result.write_text(json.dumps(expected))
            p.verify_result(result,nonce,'read')
            with self.assertRaises(ValueError):p.verify_result(result,nonce,'write')
        self.assertIn(b'previous!==nonce',p.page(nonce,'read'))
        self.assertIn(b'31000',p.page(nonce,'write'))
        for phase in ('', 'restart'):
            with self.assertRaises(ValueError):p.page(nonce,phase)

    def test_pixels_cannot_be_replaced_by_title_or_success_report(self):
        from PIL import Image
        with tempfile.TemporaryDirectory() as directory:
            capture=Path(directory)/'frame.ppm'
            for color in ((0,0,0),(128,0,0),(255,255,255)):
                Image.new('RGB',(1024,768),color).save(capture)
                with self.assertRaises(ValueError):p.verify_pixels(capture)
            Image.new('RGB',(1024,768),(0,128,64)).save(capture)
            p.verify_pixels(capture)


if __name__=='__main__':unittest.main()
