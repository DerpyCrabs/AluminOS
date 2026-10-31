import importlib.util
from pathlib import Path
import unittest
import tempfile

spec = importlib.util.spec_from_file_location('server_oracle', Path(__file__).with_name('server_oracle.py'))
oracle = importlib.util.module_from_spec(spec); spec.loader.exec_module(oracle)


class NativeServer(unittest.TestCase):
    def test_request_evidence_uses_live_fixture_stdout_not_copied_https_log(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory); (out/'https').mkdir()
            (out/'https/requests.log').write_text('DERP GET /api/events/stream status=200\n')
            self.assertEqual(oracle.fixture_requests(out), '', 'historical stream is never live completion proof')
            (out/'fixture.log').write_text('DERP GET /api/config status=200\n')
            self.assertNotIn('/api/events/stream', oracle.fixture_requests(out))
            with (out/'fixture.log').open('a') as log: log.write('DERP GET /api/events/stream status=200\n')
            self.assertIn('/api/events/stream status=200', oracle.fixture_requests(out))

    def test_default_fixture_ignores_ambient_backend_and_override_is_explicit(self):
        ambient = {'ALUMINOS_DERP_ORIGIN': 'http://personal-service:3001', 'KEEP': 'yes'}
        self.assertEqual(oracle.fixture_environment(ambient), {'KEEP': 'yes'})
        self.assertEqual(ambient['ALUMINOS_DERP_ORIGIN'], 'http://personal-service:3001')
        self.assertEqual(oracle.fixture_environment(ambient, 'http://127.0.0.1:49152'),
                         {'KEEP': 'yes', 'ALUMINOS_DERP_ORIGIN': 'http://127.0.0.1:49152'})
        with self.assertRaises(ValueError): oracle.fixture_environment(ambient, 'http://personal-service:3001')

    def test_backend_requires_explicit_owned_loopback_origin(self):
        self.assertEqual(oracle.backend_origin('http://127.0.0.1:49152'), 'http://127.0.0.1:49152')
        for value in ('http://127.0.0.1:3001', 'http://127.0.0.1:8443', 'http://127.0.0.1',
                      'http://127.0.0.1:49152/', 'http://user@127.0.0.1:49152',
                      'http://127.0.0.1:49152?x', 'https://media.example.com',
                      'http://localhost:49152', 'http://127.0.0.1:bad', 'http://127.0.0.1:049152'):
            with self.assertRaises(ValueError, msg=value): oracle.backend_origin(value)

    def test_feed_receipts_require_this_native_view_and_real_stream(self):
        serial = ('derp-feed subscribe view=3 channel=1 subscription=2\n'
                  'derp-native launch view=3 status=0 producer=1 app=2 reopen=false\n'
                  'derp-native ready view=3\n'
                  'derp-feed delivery view=3 channel=1 epoch=3 kind=0\n'
                  'derp-feed delivery view=3 channel=1 epoch=2 kind=2\n')
        requests = 'DERP GET /api/events/stream status=200\n'
        self.assertTrue(oracle.connected_feed(serial, requests, 3))
        for invalid in (serial.replace('producer=1', 'producer=0'),
                        serial.replace('ready view=3', 'ready view=4'),
                        serial.replace('channel=1 epoch=2 kind=2', 'channel=2 epoch=2 kind=2'),
                        serial.replace('epoch=2 kind=2', 'epoch=3 kind=2'),
                        serial.replace('kind=2', 'kind=1'),
                        serial.replace('epoch=3 kind=0', 'epoch=0 kind=0'),
                        serial + 'derp-feed delivery view=3 status=1 quarantined\n'):
            self.assertFalse(oracle.connected_feed(invalid, requests, 3))
        self.assertFalse(oracle.connected_feed(serial, '', 3))
        self.assertFalse(oracle.connected_feed(serial, requests*2, 3))
        self.assertFalse(oracle.connected_feed(serial, requests.replace('200', '2000'), 3))
        self.assertFalse(oracle.connected_feed(serial, requests, 4))


if __name__ == '__main__': unittest.main()
