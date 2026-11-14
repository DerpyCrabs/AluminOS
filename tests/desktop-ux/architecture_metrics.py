"""Retained lifecycle counters, not an inference of performance or race safety."""
import re


WSI = ('AluminOS: WSI completion-notify ',
       ('polls', 'waits', 'unchanged-wakes', 'gpu-watchdogs', 'display-watchdogs'))
QUEUE = ('AluminOS: GPU queue notifications ', ('waits', 'watchdogs'))
FILES = ('AluminOS: browser-native ext4-read-progress ',
         ('started', 'peak-active', 'cache-shared-bytes', 'cache-assembly-bytes',
          'cache-adopted-bytes', 'device-read-bytes', 'peak-device-reads'))


def records(serial, contract):
    prefix, keys = contract
    pattern = re.escape(prefix) + ' '.join(re.escape(key) + r'=([0-9]+)' for key in keys)
    result = []
    for line in serial.splitlines():
        if not line.startswith(prefix):
            continue
        match = re.fullmatch(pattern, line)
        if match is None:
            raise ValueError('malformed architecture metrics: ' + prefix)
        values = tuple(map(int, match.groups()))
        if any(value > (1 << 64) - 1 for value in values):
            raise ValueError('architecture counter overflow')
        result.append(dict(zip(keys, values)))
    return result


def collect(serial):
    wsi, queue, files = (records(serial, contract) for contract in (WSI, QUEUE, FILES))
    for row in wsi:
        if row['gpu-watchdogs'] + row['display-watchdogs'] > row['unchanged-wakes'] or row['unchanged-wakes'] > row['waits']:
            raise ValueError('inconsistent WSI notification counters')
    for row in queue:
        if row['watchdogs'] > row['waits']:
            raise ValueError('inconsistent GPU notification counters')
    if len(files) > 1:
        raise ValueError('duplicate system root retirement metrics')
    for row in files:
        if row['peak-active'] > 4 or row['peak-active'] > row['started']:
            raise ValueError('inconsistent filesystem concurrency counters')
        if row['cache-adopted-bytes'] > row['device-read-bytes']:
            raise ValueError('inconsistent adopted device bytes')
    watchdogs = sum(row['gpu-watchdogs'] + row['display-watchdogs'] for row in wsi) + sum(row['watchdogs'] for row in queue)
    return dict(schema=1, wsi_lifecycles=wsi, gpu_queue_lifecycles=queue,
                filesystem_retirement=files[0] if files else None,
                observed_watchdog_wakes=watchdogs,
                notification_metrics_present=bool(wsi or queue),
                filesystem_metrics_present=bool(files),
                scope='Lifecycle counters only; missing retirement is not zero activity. '
                      'Watchdog wakes are retained, not hidden as successful notifications. '
                      'Shared cache bytes exclude client copies and DMA; no end-to-end zero-copy claim.')
