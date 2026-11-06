import copy
import unittest
from results import summarize

class ResultsTests(unittest.TestCase):
    def setUp(self):
        self.rows = [dict(fs=fs, repetition=r, workers=w, operation=op,
                         wall_seconds=float(r+2), drain_seconds=.1, worker_seconds=[1.0]*w)
                     for fs in ('ext4', 'xfs', 'btrfs') for r in range(3)
                     for w in (1, 4) for op in ('clean', 'install')]

    def test_complete(self):
        result = summarize(self.rows)
        self.assertEqual(len(result), 12)
        self.assertEqual(result[0]['median_seconds'], 3.5)
        self.assertEqual(result[0]['samples'], 2)

    def test_rejects_partial_duplicate_missing_worker_and_bad_time(self):
        candidates = [self.rows[:-1], self.rows + [self.rows[0]]]
        for key, value in [('worker_seconds', []), ('wall_seconds', float('nan')),
                           ('wall_seconds', .5), ('drain_seconds', -1)]:
            rows = copy.deepcopy(self.rows)
            rows[0][key] = value
            candidates.append(rows)
        for rows in candidates:
            with self.subTest(rows=len(rows)), self.assertRaises(ValueError):
                summarize(rows)

if __name__ == '__main__':
    unittest.main()
