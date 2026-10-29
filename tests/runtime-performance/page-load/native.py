#!/usr/bin/env python3
"""Spark3-only cold native page-load collection through the real QMP harness."""
import argparse, hashlib, json, os, pathlib, platform, subprocess, time
from PIL import Image
from host_state import capture as capture_host_state
from visual_timing import VisualTimeline, navigation_events, native_profile_window

CANDIDATE = 'osreservecommit01@64a7fe52932655e3190a57e9c405482bbf9a88f49e784b0a1104f8a1f0444224'

def navigate(control, url):
    # Native chrome focus selects all. Separate newline-committed bounded input
    # commands preserve actual QMP ACKs; the guest timestamps Navigate itself.
    commands=navigation_events(url)
    with control.open('a') as stream:
        for events in commands:stream.write(json.dumps(events)+'\n')
        stream.flush()

def collect(root, output, page, cpus, trial, *, candidate=CANDIDATE):
    if platform.node() != 'spark-acb5':
        raise RuntimeError('Native page-load measurements run only on spark-3')
    case = ('browser-speedometer-smp' if page == 'speedometer' else 'browser-google-smp') + ('-single' if cpus == 1 else '')
    label = f'native{cpus}-{page}-{trial:02}'
    directory = output / label
    directory.mkdir()
    logs = root / 'target/xtask/logs'
    before = set(logs.glob('run-*'))
    env = dict(os.environ, ALUMINOS_PAGE_LOAD='1', ALUMINOS_ARM_BROWSER_CANDIDATE=candidate,
               ALUMINOS_QEMU_PINNING='5:9' if cpus == 1 else '5,6,7,8:9', CARGO_BUILD_JOBS='4')
    command = ['cargo', '+nightly-2026-10-26', 'xtask', 'run', '--target', 'aarch64', '--case', case, '--timeout', '180']
    (directory/'command.json').write_text(json.dumps({'argv':command,'case':case,'candidate':candidate,'cpus':cpus,
        'profile_frequency_hz':99},indent=2))
    with (directory/'harness.log').open('w') as log:
        child = subprocess.Popen(command, cwd=root, env=env, stdout=log, stderr=subprocess.STDOUT)
        guest = None; profile = None; nav_seen = None; navigated = False; seen = 0; selected = None
        timeline = VisualTimeline()
        deadline = time.monotonic()+300
        try:
            while time.monotonic() < deadline:
                if guest is None:
                    candidates = [g for invocation in set(logs.glob('run-*'))-before for g in invocation.glob(f'aarch64-{case}-*') if g.is_dir()]
                    if len(candidates) > 1: raise RuntimeError('ambiguous guest identity')
                    if candidates: guest = candidates[0]; (directory/'guest.txt').write_text(str(guest)+'\n')
                if guest is not None:
                    affinity = guest/'affinity.json'
                    if profile is None and affinity.exists():
                        identity = json.loads(affinity.read_text())
                        with (directory/'profile.log').open('w') as log_profile:
                            profile = subprocess.Popen(['python3',str(root/'tests/runtime-performance/pc-profile/record-guest.py'),str(guest),str(identity['pid']),'--seconds','180','--frequency','99'],stdout=log_profile,stderr=subprocess.STDOUT)
                    serial = (guest/'serial.log').read_text(errors='replace') if (guest/'serial.log').exists() else ''
                    if not navigated and 'browser-startup stage=pump ns=' in serial and 'page-load-paint ns=' in serial:
                        identity = json.loads(affinity.read_text())
                        capture_host_state(identity['pid'], directory/'backing-before.json', identity['starttime'])
                        url = 'https://aluminos.test/speedometer/' if page == 'speedometer' else 'https://www.google.com/'
                        navigate(guest/'google-input.jsonl', url)
                        navigated = True
                    if nav_seen is None and 'page-load-navigation ns=' in serial:
                        nav_seen = time.monotonic_ns()
                    if nav_seen is not None and '"url":"about:error"' in serial.split('page-load-navigation ns=',1)[1]:
                        (directory/'rejected.json').write_text(json.dumps({
                            'reason':'explicit browser error page after navigation',
                            'guest':str(guest), 'accepted':False},indent=2)+'\n')
                        raise RuntimeError('rejected: explicit browser error page')
                    if any(marker in serial for marker in ('BROWSER fatal','TEST FAIL','kernel panicked','browser-fatal')):
                        raise RuntimeError('guest fatal')
                    samples = guest/'page-load-samples.jsonl'
                    records = [line for line in samples.read_text().splitlines(keepends=True) if line.endswith('\n')] if samples.exists() else []
                    for raw in records[seen:]:
                        sample = json.loads(raw); seen += 1
                        with Image.open(sample['file']) as image:
                            # Firmware captures precede the browser's fixed
                            # viewport and measured Enter; they are not samples.
                            if sample['navigation_action_elapsed_ns'] is None and image.size != (1024,768): continue
                            assert image.size == (1024,768), image.size
                            # Exact actual native content bounds, excluding frame and cursor chrome.
                            content = image.convert('RGB').crop((32,68,992,736))
                            digest = hashlib.sha256(content.tobytes()).hexdigest()
                            colors = content.getcolors(content.width * content.height)
                            nonblank = len(colors) > 32 and max(n for n, _ in colors) < content.width * content.height * .98
                        if timeline.observe(sample['capture_begin_elapsed_ns'],sample['capture_elapsed_ns'],digest,nonblank,
                            sample['navigation_action_elapsed_ns']):
                            selected = dict(sample,content_sha256=digest,host_seen_ns=time.monotonic_ns())
                        ready = navigated and 'url navigate=' in serial and ' accepted' in serial
                        if page == 'google':
                            ready = ready and '"readyState":"complete"' in serial and '"title":"Google"' in serial
                        timing = timeline.result()
                        if ready and timing is not None and selected and nav_seen is not None:
                            result = dict(configuration=f'native{cpus}', page=page, trial=trial,
                                **timing,
                                native_navigation_marker_ns=selected['navigation_ns'], native_paint_marker_ns=selected['paint_ns'],
                                **native_profile_window(selected, timing),
                                profile_frequency_hz=99,
                                guest=str(guest), visual_review='pending')
                            Image.open(selected['file']).save(directory/'final.png')
                            (directory/'measurement.json').write_text(json.dumps(result,indent=2)+'\n')
                            capture_host_state(identity['pid'], directory/'backing-after.json', identity['starttime'])
                            (guest/'page-load-stop').write_text('visual stability observed\n')
                            child.wait(timeout=30)
                            if profile is not None: profile.wait(timeout=35)
                            assert (guest/'perf-benchmark.data').exists(), 'missing native cycle capture'
                            print(json.dumps(result),flush=True)
                            return result
                    if child.poll() is not None: raise RuntimeError('harness ended before stable accepted frame')
                time.sleep(.05)
            raise TimeoutError('cold page-load deadline')
        finally:
            if child.poll() is None:
                if guest is not None: (guest/'page-load-stop').write_text('collector cleanup\n')
                try: child.wait(timeout=30)
                except subprocess.TimeoutExpired: child.terminate(); child.wait(timeout=10)
            if profile is not None and profile.poll() is None:
                # Recorder sees harness result or its bounded180s duration.
                profile.wait(timeout=200)

if __name__ == '__main__':
    p=argparse.ArgumentParser();p.add_argument('--root',type=pathlib.Path,required=True);p.add_argument('--output',type=pathlib.Path,required=True)
    p.add_argument('--trials',type=int,default=10);p.add_argument('--page',choices=['speedometer','google'],required=True);p.add_argument('--cpus',type=int,choices=[1,4],required=True)
    p.add_argument('--candidate', default=CANDIDATE)
    a=p.parse_args();assert 1 <= a.trials <= 10
    if platform.node() != 'spark-acb5': p.error('Measurements run only on spark-3')
    a.output.mkdir(parents=True,exist_ok=True)
    for trial in range(1,a.trials+1): collect(a.root.resolve(),a.output.resolve(),a.page,a.cpus,trial,candidate=a.candidate)
