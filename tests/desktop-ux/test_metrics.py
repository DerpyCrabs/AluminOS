"""Host accounting controls; execute on remote ARM runners or mind only."""
import unittest
from metrics import host_stat, process_stat, utilization


class Accounting(unittest.TestCase):
    def test_comm_can_contain_spaces_and_parentheses(self):
        fields = ['S'] + ['0'] * 21
        for index, value in ((11, 120), (12, 30), (17, 7), (19, 999), (20, 8192), (21, 4)):
            fields[index] = str(value)
        row = process_stat('123 (qemu (owned) process) ' + ' '.join(fields))
        self.assertEqual(row, dict(pid=123,state='S',user_ticks=120, system_ticks=30, threads=7,
                                  start_ticks=999, virtual_bytes=8192, rss_bytes=16384))

    def test_host_guest_ticks_are_not_double_counted(self):
        self.assertEqual(host_stat('cpu 100 10 30 500 20 3 4 5 80 8\n'),
                         {'ticks': 672, 'idle_ticks': 520})

    def test_one_cpu_is_100_percent_not_host_cpu_count(self):
        first = {'monotonic_ns': 100, 'process': dict(start_ticks=10, user_ticks=5, system_ticks=5)}
        last = {'monotonic_ns': 2_000_000_100, 'process': dict(start_ticks=10, user_ticks=165, system_ticks=45)}
        self.assertEqual(utilization(first, last, 100), 100)
        last['process']['start_ticks'] = 11
        with self.assertRaises(ValueError):
            utilization(first, last, 100)

    def test_bad_interval_and_regression_rejected(self):
        row = {'monotonic_ns': 1, 'process': dict(start_ticks=1, user_ticks=5, system_ticks=5)}
        with self.assertRaises(ValueError):
            utilization(row, row, 100)
        other = {'monotonic_ns': 1_000_000_001, 'process': dict(start_ticks=1, user_ticks=0, system_ticks=0)}
        with self.assertRaises(ValueError):
            utilization(row, other, 100)


if __name__ == '__main__':
    unittest.main()
