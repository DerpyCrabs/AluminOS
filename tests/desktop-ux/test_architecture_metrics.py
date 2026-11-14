import unittest
from architecture_metrics import collect


class ArchitectureMetrics(unittest.TestCase):
    def test_missing_shutdown_does_not_claim_zero_cost_or_parallelism(self):
        result = collect('ordinary live desktop\n')
        self.assertFalse(result['notification_metrics_present'])
        self.assertFalse(result['filesystem_metrics_present'])
        self.assertIsNone(result['filesystem_retirement'])

    def test_preserves_each_output_lifecycle_and_watchdog_fallback(self):
        serial = ('AluminOS: WSI completion-notify polls=12 waits=5 unchanged-wakes=1 gpu-watchdogs=1 display-watchdogs=0\n'
                  'AluminOS: WSI completion-notify polls=10 waits=4 unchanged-wakes=0 gpu-watchdogs=0 display-watchdogs=0\n'
                  'AluminOS: GPU queue notifications waits=8 watchdogs=2\n')
        result = collect(serial)
        self.assertEqual(len(result['wsi_lifecycles']), 2)
        self.assertEqual(result['observed_watchdog_wakes'], 3)
        self.assertTrue(result['notification_metrics_present'])

    def test_cache_sharing_is_not_mislabeled_as_end_to_end_zero_copy(self):
        serial = ('AluminOS: browser-native ext4-read-progress started=8 peak-active=4 '
                  'cache-shared-bytes=32768 cache-assembly-bytes=4096 cache-adopted-bytes=8192 '
                  'device-read-bytes=12288 peak-device-reads=2\n')
        row = collect(serial)['filesystem_retirement']
        self.assertEqual(row['peak-active'], 4)
        self.assertEqual(row['peak-device-reads'], 2)
        self.assertEqual(row['cache-assembly-bytes'], 4096)
        with self.assertRaises(ValueError):
            collect(serial + serial)
        for bad in [serial.replace('peak-active=4', 'peak-active=5'),
                    serial.replace('started=8', 'started=1'),
                    serial.replace('device-read-bytes=12288', 'device-read-bytes=4096')]:
            with self.assertRaises(ValueError):
                collect(bad)

    def test_malformed_and_impossible_counters_fail(self):
        for serial in ['AluminOS: GPU queue notifications waits=-1 watchdogs=0',
                       'AluminOS: GPU queue notifications waits=1 watchdogs=2',
                       'AluminOS: GPU queue notifications waits=1',
                       'AluminOS: GPU queue notifications waits=' + str(1 << 64) + ' watchdogs=0',
                       'AluminOS: WSI completion-notify polls=2 waits=1 unchanged-wakes=0 gpu-watchdogs=1 display-watchdogs=0']:
            with self.assertRaises(ValueError):
                collect(serial)


if __name__ == '__main__':
    unittest.main()
