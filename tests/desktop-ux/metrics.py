"""Low-frequency host accounting for an explicitly owned QEMU process."""
import json
import os
from pathlib import Path
import threading
import time


def process_stat(text, page_size=4096):
    end = text.rfind(')')
    if end < 0:
        raise ValueError('missing process comm')
    fields = text[end + 2:].split()
    if len(fields) < 22:
        raise ValueError('short process stat')
    return {'user_ticks': int(fields[11]), 'system_ticks': int(fields[12]),
            'threads': int(fields[17]), 'start_ticks': int(fields[19]),
            'virtual_bytes': int(fields[20]), 'rss_bytes': int(fields[21]) * page_size}


def host_stat(text):
    fields = next(line.split()[1:] for line in text.splitlines() if line.startswith('cpu '))
    # guest/guest_nice are already included in user/nice. Do not count twice.
    values = [int(v) for v in fields[:8]]
    if len(values) < 5:
        raise ValueError('short host stat')
    return {'ticks': sum(values), 'idle_ticks': values[3] + values[4]}


def utilization(first, last, ticks_per_second):
    elapsed = (last['monotonic_ns'] - first['monotonic_ns']) / 1e9
    if elapsed <= 0 or ticks_per_second <= 0:
        raise ValueError('invalid accounting interval')
    if first['process']['start_ticks'] != last['process']['start_ticks']:
        raise ValueError('process identity changed')
    ticks = sum(last['process'][k] - first['process'][k] for k in ('user_ticks', 'system_ticks'))
    if ticks < 0:
        raise ValueError('CPU counter regressed')
    return 100 * ticks / ticks_per_second / elapsed


class Sampler:
    def __init__(self, pid, output, vcpu_threads=(), interval=1.0, proc=Path('/proc')):
        if not isinstance(pid, int) or pid <= 0 or interval < 1:
            raise ValueError('explicit owned PID and sparse sampling required')
        self.pid, self.output, self.proc = pid, Path(output), Path(proc)
        self.ticks = os.sysconf('SC_CLK_TCK')
        self.page = os.sysconf('SC_PAGE_SIZE')
        self.identity = process_stat((self.proc / str(pid) / 'stat').read_text(), self.page)['start_ticks']
        self.vcpus = tuple(int(tid) for tid in vcpu_threads)
        self.interval = interval
        self.stop = threading.Event()
        self.worker = None
        self.samples = []
        self.error = None

    def _sample(self):
        started = time.monotonic_ns()
        process = process_stat((self.proc / str(self.pid) / 'stat').read_text(), self.page)
        if process['start_ticks'] != self.identity:
            raise ValueError('owned QEMU PID reused')
        row = {'monotonic_ns': started, 'wall_ns': time.time_ns(), 'process': process,
               'host': host_stat((self.proc / 'stat').read_text()),
               'loadavg': (self.proc / 'loadavg').read_text().strip(), 'vcpus': {}}
        for tid in self.vcpus:
            row['vcpus'][str(tid)] = process_stat(
                (self.proc / str(self.pid) / 'task' / str(tid) / 'stat').read_text(), self.page)
        row['probe_read_ns'] = time.monotonic_ns() - started
        self.samples.append(row)
        return row

    def _run(self):
        with self.output.open('x') as stream:
            stream.write(json.dumps({'kind': 'metadata', 'pid': self.pid,
                'start_ticks': self.identity, 'ticks_per_second': self.ticks,
                'page_size': self.page, 'vcpu_threads': self.vcpus,
                'interval_seconds': self.interval, 'host_cpus': os.cpu_count(),
                'probe_cost': 'proc reads only; JSON/file write excluded',
                'cpu_accounting': 'utime+stime includes guest; one full CPU equals100%'}) + '\n')
            while not self.stop.is_set():
                try:
                    stream.write(json.dumps(self._sample()) + '\n')
                    stream.flush()
                except (OSError, ValueError) as error:
                    self.error = f'{type(error).__name__}: {error}'
                    stream.write(json.dumps({'kind': 'sampling-ended', 'error': self.error}) + '\n')
                    break
                self.stop.wait(self.interval)

    def __enter__(self):
        self.output.parent.mkdir(parents=True, exist_ok=True)
        self.worker = threading.Thread(target=self._run, name='owned-qemu-accounting', daemon=True)
        self.worker.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.worker.join(timeout=5)
        if self.worker.is_alive():
            raise RuntimeError('host sampler did not stop')
        summary = {'samples': len(self.samples), 'error': self.error,
                   'interval_seconds': self.interval}
        if self.samples:
            summary['peak_rss_bytes'] = max(x['process']['rss_bytes'] for x in self.samples)
            summary['max_probe_read_ms'] = max(x['probe_read_ns'] for x in self.samples) / 1e6
        if len(self.samples) >= 2:
            first, last = self.samples[0], self.samples[-1]
            summary['elapsed_seconds'] = (last['monotonic_ns'] - first['monotonic_ns']) / 1e9
            summary['process_cpu_percent'] = utilization(first, last, self.ticks)
            summary['vcpu_cpu_percent'] = {}
            for tid in first['vcpus'].keys() & last['vcpus'].keys():
                a, b = dict(first, process=first['vcpus'][tid]), dict(last, process=last['vcpus'][tid])
                summary['vcpu_cpu_percent'][tid] = utilization(a, b, self.ticks)
        self.output.with_suffix('.summary.json').write_text(json.dumps(summary, indent=2) + '\n')
