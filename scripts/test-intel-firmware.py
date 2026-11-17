import hashlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec=importlib.util.spec_from_file_location('intel_firmware',Path(__file__).with_name('prepare-intel-firmware.py'))
firmware=importlib.util.module_from_spec(spec);spec.loader.exec_module(firmware)

class FirmwareInputs(unittest.TestCase):
    def test_authenticated_cache_and_license_are_required(self):
        payloads={'image':b'firmware bytes','license':b'license bytes'}
        pins={name:(name,len(data),hashlib.sha256(data).hexdigest()) for name,data in payloads.items()}
        with tempfile.TemporaryDirectory() as tmp,patch.object(firmware,'INPUTS',pins):
            cache=Path(tmp)/'cache';out=Path(tmp)/'out';requests=[]
            def fetch(url,timeout):
                self.assertEqual(timeout,30);requests.append(url)
                return io.BytesIO(payloads[url.rsplit('/',1)[1]])
            firmware.prepare(cache,out,fetch)
            self.assertEqual(len(requests),2)
            for name,data in payloads.items():self.assertEqual((out/name).read_bytes(),data)
            before=(out/'image').stat().st_mtime_ns
            firmware.prepare(cache,out,lambda *a,**kw:self.fail('network used with valid cache'))
            self.assertEqual((out/'image').stat().st_mtime_ns,before)
            (out/'image').write_bytes(b'bad output')
            firmware.prepare(cache,out,fetch)
            self.assertEqual((out/'image').read_bytes(),payloads['image'])
            (cache/'license').write_bytes(b'corrupt cache')
            (out/'image').write_bytes(b'existing output')
            with self.assertRaises(ValueError):firmware.prepare(cache,out,fetch)
            self.assertEqual((out/'image').read_bytes(),b'existing output')
            self.assertEqual(len(requests),2)

    def test_untrusted_download_never_becomes_build_input(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache=Path(tmp)/'cache';out=Path(tmp)/'out'
            with self.assertRaises(ValueError):
                firmware.prepare(cache,out,lambda *a,**kw:io.BytesIO(b'<html>error</html>'))
            self.assertFalse(out.exists());self.assertFalse(cache.exists())
        digest=hashlib.sha256(b'abc').hexdigest()
        with self.assertRaises(ValueError):firmware.verify(b'abc',4,digest)
        with self.assertRaises(ValueError):firmware.verify(b'abd',3,digest)

if __name__=='__main__':unittest.main()
