import errno
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import urllib.error
import backend_schema as schema


class BackendSchema(unittest.TestCase):
    def test_time_wait_after_reap_is_distinct_from_live_listener(self):
        self.assertTrue(schema.cleanup_valid(reaped=True,proc_gone=True,rows=[{'state':'06'}],bind_error=errno.EADDRINUSE))
        self.assertTrue(schema.cleanup_valid(reaped=True,proc_gone=True,rows=[],bind_error=None))
        for change in [dict(reaped=False),dict(proc_gone=False),dict(rows=[{'state':'0A'}]),dict(rows=[]),dict(bind_error=errno.EACCES)]:
            values=dict(reaped=True,proc_gone=True,rows=[{'state':'06'}],bind_error=errno.EADDRINUSE)|change
            with self.subTest(change=change):self.assertFalse(schema.cleanup_valid(**values))
    def test_actual_local_port_only(self):
        text='header\n 0: 0100007F:1234 0100007F:9999 06 rest\n 1: 0100007F:8888 0100007F:1234 0A rest\n'
        rows=schema.port_rows(text,0x1234);self.assertEqual(len(rows),1);self.assertEqual(rows[0]['state'],'06')
    def test_transport_exception_is_written_and_hashed_before_return(self):
        with tempfile.TemporaryDirectory() as temp:
            out=Path(temp)/'http';exchange=schema.Exchanges(out,12345)
            with patch.object(schema.urllib.request,'urlopen',side_effect=urllib.error.URLError('retained')):
                with self.assertRaises(urllib.error.URLError):exchange.request('POST','/api/file-jobs',{'operation':'copy'})
            self.assertIn('retained',(out/'001.json').read_text())
            self.assertEqual((out/'001.sha256').read_text().strip(),schema.closed.digest(out/'001.json'))
    def test_response_is_retained_even_when_json_decode_fails(self):
        from io import BytesIO
        with tempfile.TemporaryDirectory() as temp:
            body=BytesIO(b'invalid');body.status=200;body.headers={}
            exchange=schema.Exchanges(Path(temp)/'http',12345)
            with patch.object(schema.urllib.request,'urlopen',return_value=body):
                with self.assertRaises(ValueError):exchange.request('GET','/api/config')
            self.assertIn(b'invalid'.hex(),(Path(temp)/'http/001.json').read_text())


if __name__=='__main__':unittest.main()
