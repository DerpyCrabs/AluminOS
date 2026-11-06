"""Validate completed measurements before computing aggregate results."""
import json
import math
import statistics
import tarfile

def summarize(rows):
    expected = {(fs, repeat, workers, operation)
                for fs in ('ext4', 'xfs', 'btrfs') for repeat in range(3)
                for workers in (1, 4) for operation in ('clean', 'install')}
    seen = set()
    for row in rows:
        key = (row['fs'], row['repetition'], row['workers'], row['operation'])
        if key not in expected or key in seen:
            raise ValueError('unexpected or duplicate measurement')
        seen.add(key)
        if len(row['worker_seconds']) != row['workers']:
            raise ValueError('missing worker')
        values = [row['wall_seconds'], row['drain_seconds'], *row['worker_seconds']]
        if not all(math.isfinite(v) and v >= 0 for v in values) or row['wall_seconds'] <= 0:
            raise ValueError('invalid duration')
        if max(row['worker_seconds']) > row['wall_seconds']:
            raise ValueError('worker exceeds batch duration')
    if seen != expected:
        raise ValueError('incomplete benchmark')
    summary = []
    for fs in ('ext4', 'xfs', 'btrfs'):
        for workers in (1, 4):
            for operation in ('clean', 'install'):
                # Retain round zero as a pilot; aggregate the two complete
                # rotated rounds after guest restart and pre-boot CPU pinning.
                group = [r for r in rows if r['repetition'] > 0 and (r['fs'], r['workers'], r['operation']) == (fs, workers, operation)]
                values = [r['wall_seconds'] for r in group]
                summary.append(dict(fs=fs, workers=workers, operation=operation, samples=len(group),
                    median_seconds=statistics.median(values), min_seconds=min(values), max_seconds=max(values),
                    median_drain_seconds=statistics.median(r['drain_seconds'] for r in group)))
    return summary

def from_archive(path):
    with tarfile.open(path) as archive:
        complete = json.load(archive.extractfile('./complete.json'))
        if complete != {'passed': True, 'measurements': 36}:
            raise ValueError('missing completion marker')
        return summarize(json.load(archive.extractfile('./results.json')))

if __name__ == '__main__':
    import sys
    print(json.dumps(from_archive(sys.argv[1]), indent=2))
