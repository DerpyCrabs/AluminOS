"""Low-frequency host accounting for an explicitly owned QEMU process."""
import json
import os
from pathlib import Path
import threading
import time
from contextlib import contextmanager


def process_stat(text, page_size=4096):
    end = text.rfind(')')
    if end < 0:
        raise ValueError('missing process comm')
    fields = text[end + 2:].split()
    if len(fields) < 22:
        raise ValueError('short process stat')
    pid=int(text[:text.find('(')].strip())
    if pid<=0:raise ValueError('invalid proc PID')
    return {'pid':pid,'state':fields[0],'user_ticks': int(fields[11]), 'system_ticks': int(fields[12]),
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
        if type(pid) is not int or not 0<pid<=0x7fffffff or interval < 1:
            raise ValueError('explicit owned PID and sparse sampling required')
        self.pid, self.output, self.proc = pid, Path(output), Path(proc)
        self.ticks = os.sysconf('SC_CLK_TCK')
        self.page = os.sysconf('SC_PAGE_SIZE')
        self.vcpus = tuple(vcpu_threads)
        if any(type(tid) is not int or not 0<tid<=0x7fffffff for tid in self.vcpus) or len(set(self.vcpus))!=len(self.vcpus):
            raise ValueError('unique positive integer vCPU TIDs required')
        started=time.monotonic_ns();raw={'process':None,'tasks':{}}
        self.admitted={'monotonic_ns':started,'vcpus':{}}
        try:
            raw['process']=(self.proc/str(pid)/'stat').read_text()
            first=process_stat(raw['process'],self.page)
            if first['pid']!=pid or first['start_ticks']<=0 or first['state'] in ('T','t','Z','X'):raise ValueError('invalid owned process identity')
            self.identity=first['start_ticks'];self.thread_identities={}
            self.admitted['process']=first
            for tid in self.vcpus:
                raw['tasks'][str(tid)]=(self.proc/str(pid)/'task'/str(tid)/'stat').read_text()
                task=process_stat(raw['tasks'][str(tid)],self.page)
                if task['pid']!=tid or task['start_ticks']<=0 or task['state'] in ('T','t','Z','X'):raise ValueError('invalid owned vCPU task identity')
                self.thread_identities[tid]=task['start_ticks']
                self.admitted['vcpus'][str(tid)]=task
        except BaseException as error:
            raw['error']=f'{type(error).__name__}: {error}';raise
        finally:
            raw.update(pid=pid,vcpu_threads=self.vcpus,read_start_ns=started,read_end_ns=time.monotonic_ns())
            self.output.parent.mkdir(parents=True,exist_ok=True)
            with self.output.with_suffix('.admission.json').open('x') as receipt:json.dump(raw,receipt)
        self.interval = interval
        self.stop = threading.Event()
        self.worker = None
        self.samples = []
        self.error = None
        self.cleanup_error = None
        self.health = threading.Lock()

    @contextmanager
    def input_guard(self):
        # Linearize input admission with terminal sampling-error publication.
        # An already admitted command finishes; no subsequent command is sent.
        with self.health:
            if self.error is not None:raise RuntimeError('host sampling failed: '+self.error)
            yield

    def _sample(self):
        started = time.monotonic_ns()
        self.failed_sample={'read_start_ns':started,'raw_process_stat':None,'raw_vcpu_stats':{}}
        raw_process=(self.proc/str(self.pid)/'stat').read_text()
        self.failed_sample['raw_process_stat']=raw_process
        process = process_stat(raw_process, self.page)
        if process['pid']!=self.pid or process['state'] in ('T','t','Z','X') or process['start_ticks'] != self.identity:
            raise ValueError('owned QEMU PID reused')
        row = {'monotonic_ns': started, 'wall_ns': time.time_ns(), 'process': process,
               'host': host_stat((self.proc / 'stat').read_text()),
               'loadavg': (self.proc / 'loadavg').read_text().strip(), 'vcpus': {},
               'raw_process_stat':raw_process,'raw_vcpu_stats':{},'read_start_ns':started}
        for tid in self.vcpus:
            raw=(self.proc/str(self.pid)/'task'/str(tid)/'stat').read_text()
            self.failed_sample['raw_vcpu_stats'][str(tid)]=raw
            task=process_stat(raw,self.page)
            if task['pid']!=tid or task['state'] in ('T','t','Z','X') or task['start_ticks']!=self.thread_identities[tid]:
                raise ValueError('owned vCPU thread identity changed')
            row['vcpus'][str(tid)]=task;row['raw_vcpu_stats'][str(tid)]=raw
        row['read_end_ns']=time.monotonic_ns()
        row['probe_read_ns'] = row['read_end_ns'] - started
        previous=self.samples[-1] if self.samples else self.admitted
        if row['read_end_ns']<started or started<=previous['monotonic_ns']:
            raise ValueError('sampling clock regressed')
        for before,after in [(previous['process'],process)]+[(previous['vcpus'][str(tid)],row['vcpus'][str(tid)]) for tid in self.vcpus]:
            if any(after[key]<before[key] for key in ('user_ticks','system_ticks')):raise ValueError('CPU counter regressed')
        self.samples.append(row)
        return row

    def _run(self):
        try:
            self._collect()
        except Exception as error:
            with self.health:self.error = f'{type(error).__name__}: {error}'
            failure={'kind':'sampling-ended','error':self.error,
                     'failed_sample':dict(getattr(self,'failed_sample',{}),read_end_ns=time.monotonic_ns())}
            # Keep raw partial reads even when the main output could not open.
            try:self.output.with_suffix('.failure.json').write_text(json.dumps(failure)+'\n')
            except OSError:pass # The in-memory terminal error still gates input/exit.

    def _collect(self):
        with self.output.open('x') as stream:
            stream.write(json.dumps({'kind': 'metadata', 'pid': self.pid,
                'start_ticks': self.identity, 'vcpu_start_ticks':self.thread_identities, 'ticks_per_second': self.ticks,
                'page_size': self.page, 'vcpu_threads': self.vcpus,
                'interval_seconds': self.interval, 'host_cpus': os.cpu_count(),
                'probe_cost': 'proc reads only; JSON/file write excluded',
                'cpu_accounting': 'utime+stime includes guest; one full CPU equals100%'}) + '\n')
            while not self.stop.is_set():
                try:
                    stream.write(json.dumps(self._sample()) + '\n')
                    stream.flush()
                except (OSError, ValueError) as error:
                    with self.health:self.error = f'{type(error).__name__}: {error}'
                    stream.write(json.dumps({'kind': 'sampling-ended', 'error': self.error, 'failed_sample':dict(getattr(self,'failed_sample',{}),read_end_ns=time.monotonic_ns())}) + '\n')
                    break
                self.stop.wait(self.interval)

    def __enter__(self):
        if self.worker is not None:raise RuntimeError('host sampler already started')
        self.output.parent.mkdir(parents=True, exist_ok=True)
        self.worker = threading.Thread(target=self._run, name='owned-qemu-accounting', daemon=True)
        self.worker.start()
        return self

    def __exit__(self, error_type, error, traceback):
        try:
            self._finish()
        except BaseException as secondary:
            self.cleanup_error = f'{type(secondary).__name__}: {secondary}'
            if error is None:raise
        if self.error is not None and error is None:
            raise RuntimeError('host sampling failed: '+self.error)

    def _finish(self):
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
