"""Check Cyberpunk 2077's own report and compare two guest evidence directories."""
import argparse
import csv
import json
import math
from pathlib import Path


METRICS = ('averageFps', 'minFps', 'maxFps', 'time', 'frameNumber')
# The Wine/DXGI adapter name can be spoofed. run.py checks NVK in the actual game log.
SYSTEM = ('gpuName', 'gpuMemory', 'gpuDriverVersion', 'cpuName', 'systemMemory',
          'osName', 'osVersion')
EXPECTED = {
    'gameVersion': '2.31',
    'benchmarkName': r'base\streaming\test\benchmark\benchmark.gamedef',
    'renderWidth': 1280, 'renderHeight': 720,
    'upscalingType': 2, 'FSR2Enabled': True, 'FSR2Quality': 0,
    'frameGenerationType': 0, 'DLSSFrameGenEnabled': False,
    'DLSSMultiFrameGenEnabled': False, 'FSR3FrameGenEnabled': False,
    'XeSSFrameGenEnabled': False, 'DRSEnabled': False,
    'rayTracingEnabled': False, 'rayTracedPathTracingEnabled': False,
}
HEADER = ['Frame index', 'Frame time (ms)', 'DLSS Frame Generation (ms)',
          'FSR3 Frame Generation (ms)', 'XeSS Frame Generation (ms)',
          'CPU memory (MB)', 'GPU memory (MB)']


def check_frames(path, count, elapsed):
    with path.open(encoding='utf-8-sig', newline='') as stream:
        rows = csv.reader(stream, skipinitialspace=True, strict=True)
        if next(rows, None) != HEADER:
            raise ValueError('unexpected frames.csv header')
        times = []
        seen = 0
        for row in rows:
            # 2.31 advertises memory columns but normally omits both values.
            if len(row) not in (5, 7) or row[0] != str(seen):
                raise ValueError(f'bad or missing frame {seen}')
            values = [float(field) for field in row[1:]]
            if values[0] <= 0 or not all(math.isfinite(x) and x >= 0 for x in values):
                raise ValueError(f'invalid timings for frame {seen}')
            times.append(values[0])
            seen += 1
        if seen != count:
            raise ValueError(f'frames.csv has {seen} frames, expected {count}')
        total_ms = math.fsum(times)
        # Across 17 complete Mind runs the two timers differed by up to 0.057%.
        if not math.isclose(total_ms / 1000, elapsed, rel_tol=0.002):
            raise ValueError(f'frames.csv duration {total_ms / 1000:g}s differs from {elapsed:g}s')
        # Near the target the game's summary and the CSV timer can straddle
        # the threshold. Keep both unrounded and include every frame.
        times.sort()
        return {'csvAverageFps': 1000 * count / total_ms,
                'p95FrameMs': times[math.ceil(0.95 * count) - 1],
                'framesOver30FpsBudget': sum(t > 1000 / 30 for t in times),
                'framesOver40FpsBudget': sum(t > 25 for t in times),
                'framesOver45FpsBudget': sum(t > 1000 / 45 for t in times)}


EXPECTED_DLSS = {
    'gameVersion': '2.31',
    'benchmarkName': r'base\streaming\test\benchmark\benchmark.gamedef',
    'renderWidth': 1280, 'renderHeight': 720,
    'upscalingType': 1, 'DLSSEnabled': True, 'DLSSPreset': 0, 'DLSSQuality': 0,
    'FSR2Enabled': False,
    'frameGenerationType': 0, 'DLSSFrameGenEnabled': False,
    'DLSSMultiFrameGenEnabled': False, 'FSR3FrameGenEnabled': False,
    'XeSSFrameGenEnabled': False, 'DRSEnabled': False,
    'rayTracingEnabled': False, 'rayTracedPathTracingEnabled': False,
}


def validate(guest: Path, *, dlss: bool = False) -> dict:
    try:
        doc = json.loads((guest / 'benchmark.json').read_text(encoding='utf-8-sig'))
        if not isinstance(doc, dict) or doc.get('RootType') != 'worldBenchmarkSummary':
            raise ValueError('expected worldBenchmarkSummary')
        data = doc['Data']
        if not isinstance(data, dict):
            raise ValueError('invalid benchmark Data')
        expected_map = EXPECTED_DLSS if dlss else EXPECTED
        for key, expected in expected_map.items():
            if type(data[key]) is not type(expected) or data[key] != expected:
                raise ValueError(f'unexpected {key} {data[key]!r}')
        for key in ('presetName', 'presetLocalizedName', 'textureQualityPresetLocalizedName'):
            if not isinstance(data[key], str) or not data[key]:
                raise ValueError(f'invalid {key}')
        if (type(data['windowMode']) is not int or type(data['verticalSync']) is not bool
                or type(data['fpsClamp']) is not int):
            raise ValueError('invalid video settings')
        if not dlss and type(data['FSR2Sharpness']) not in (int, float):
            raise ValueError('invalid video settings')
        if dlss and (type(data.get('upscalingType')) is not int or data['upscalingType'] == 0):
            raise ValueError(f'unexpected upscalingType {data.get("upscalingType")!r}')
        metrics = {key: data[key] for key in METRICS}
        avg, low, high, elapsed, count = metrics.values()
        if (not all(type(v) in (float, int) and math.isfinite(v) and v > 0 for v in metrics.values())
                or type(count) is not int or elapsed < 60 or not low <= avg <= high
                or not math.isclose(avg, count / elapsed, rel_tol=1e-5)):
            raise ValueError(f'inconsistent or incomplete benchmark {metrics}')
        timings = check_frames(guest / 'frames.csv', count, elapsed)
        profile = {k: v for k, v in data.items() if k not in METRICS + SYSTEM}
        # Include every reported setting, even settings added by a later build.
        json.dumps(profile, allow_nan=False)
        return {**metrics, **timings, 'profile': profile,
                'bothTimersAtLeast40Fps': min(avg, timings['csvAverageFps']) >= 40,
                'bothTimersAtLeast45Fps': min(avg, timings['csvAverageFps']) >= 45}
    except (OSError, KeyError, ValueError, OverflowError, csv.Error) as error:
        raise RuntimeError(f'{guest}: invalid Cyberpunk benchmark: {error}') from error


def compare(baseline: Path, candidate: Path) -> dict:
    first, second = validate(baseline), validate(candidate)
    profiles = [root / 'graphics-profile.json' for root in (baseline, candidate)]
    if any(p.exists() for p in profiles) and (not all(p.is_file() for p in profiles)
            or profiles[0].read_bytes() != profiles[1].read_bytes()):
        raise RuntimeError('Cyberpunk input graphics profiles differ or one is missing')
    a, b = first.pop('profile'), second.pop('profile')
    different = [key for key in sorted(a.keys() | b.keys())
                 if key not in a or key not in b or type(a[key]) is not type(b[key]) or a[key] != b[key]]
    if different:
        raise RuntimeError(f'Cyberpunk settings differ: {", ".join(different)}')
    return {'profile': a, 'baseline': first, 'candidate': second,
            'bothTimersMatchOrBeatBaseline': all(second[k] >= first[k] for k in
                                                ('averageFps', 'csvAverageFps')),
            'averageFpsChangePercent': 100 * (second['averageFps'] / first['averageFps'] - 1)}


if __name__ == '__main__':
    import sys

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('baseline', type=Path, nargs='?')
    parser.add_argument('candidate', type=Path, nargs='?')
    parser.add_argument('--test', action='store_true', help='run report validator tests')
    args = parser.parse_args()
    if not args.test:
        if not args.baseline or not args.candidate:
            parser.error('expected baseline and candidate guest directories')
        try:
            print(json.dumps(compare(args.baseline, args.candidate), indent=2))
        except RuntimeError as error:
            parser.error(str(error))
        sys.exit(0)

    import subprocess
    import tempfile
    import unittest

    class BenchmarkTests(unittest.TestCase):
        def setUp(self):
            tmp = tempfile.TemporaryDirectory()
            self.addCleanup(tmp.cleanup)
            self.a, self.b = Path(tmp.name) / 'a', Path(tmp.name) / 'b'
            self.write(self.a)

        def write(self, dest, n=1000, ms=64.03, **overrides):
            dest.mkdir(exist_ok=True)
            data = dict(EXPECTED, gpuName='NVIDIA RTX A2000 (NVK GA106)', presetName='Custom',
                        presetLocalizedName='Custom', textureQualityPresetLocalizedName='High',
                        verticalSync=False, fpsClamp=-1, windowMode=1, FSR2Sharpness=0.5,
                        averageFps=n / 64, minFps=10, maxFps=35, time=64, frameNumber=n)
            data.update(overrides)
            (dest / 'benchmark.json').write_text(json.dumps({'RootType': 'worldBenchmarkSummary',
                                                            'Data': data}))
            (dest / 'frames.csv').write_text(', '.join(HEADER) + '\n' + ''.join(
                f'{i}, {ms}, {ms}, {ms}, {ms}\n' for i in range(n)))

        def test_valid_comparison(self):
            self.write(self.b, 2000, 32, gpuName='AMD')
            output = subprocess.check_output([sys.executable, '-B', __file__, self.a, self.b])
            self.assertEqual(json.loads(output)['averageFpsChangePercent'], 100)

        def test_independent_frame_timer(self):
            self.write(self.b, 1921, 33.335)
            stats = compare(self.a, self.b)['candidate']
            self.assertGreater(stats['averageFps'], 30)
            self.assertLess(stats['csvAverageFps'], 30)
            self.assertEqual(stats['framesOver30FpsBudget'], 1921)
            self.assertEqual(stats['p95FrameMs'], 33.335)

        def test_matching_control_requires_each_unrounded_timer(self):
            for n, ms, passes in [(1000, 64.03, True), (1001, 63.99, True),
                                  (1001, 64.031, False), (999, 64.02, False)]:
                self.write(self.b, n, ms)
                self.assertIs(compare(self.a, self.b)['bothTimersMatchOrBeatBaseline'], passes)

        def test_40_fps_requires_both_unrounded_averages(self):
            for frames, ms, passed in [(2560, 25, True), (2561, 25.001, False),
                                        (2559, 24.999, False), (2561, 24.99, True)]:
                self.write(self.b, frames, ms, maxFps=55)
                stats = validate(self.b)
                self.assertIs(stats['bothTimersAtLeast40Fps'], passed)
                self.assertEqual(stats['framesOver40FpsBudget'], frames if ms > 25 else 0)

        def test_45_fps_requires_both_unrounded_averages(self):
            for frames, ms, passed in [(2880, 22.222, True), (2881, 22.223, False),
                                        (2879, 22.221, False), (2881, 22.22, True)]:
                self.write(self.b, frames, ms, maxFps=65)
                stats = validate(self.b)
                self.assertIs(stats['bothTimersAtLeast45Fps'], passed)
                self.assertEqual(stats['framesOver45FpsBudget'], frames if ms > 1000 / 45 else 0)

        def test_settings_differ(self):
            for option in ({'FSR2Sharpness': 0.6}, {'windowMode': 2}, {'extraOption': True}):
                self.write(self.b, **option)
                with self.assertRaisesRegex(RuntimeError, next(iter(option))):
                    compare(self.a, self.b)

        def test_dlss_validation(self):
            self.write(self.b, 3600, 17.78, maxFps=80, upscalingType=1, DLSSEnabled=True,
                       DLSSPreset=0, DLSSQuality=0, FSR2Enabled=False)
            stats = validate(self.b, dlss=True)
            self.assertTrue(stats['profile']['DLSSEnabled'])
            self.assertFalse(stats['profile']['FSR2Enabled'])
            with self.assertRaisesRegex(RuntimeError, 'upscalingType'):
                validate(self.a, dlss=True)

        def test_unreported_graphics_settings(self):
            self.write(self.b)
            (self.a / 'graphics-profile.json').write_text('{"CrowdDensity":"Low"}')
            for other in (None, 'High'):
                if other:
                    (self.b / 'graphics-profile.json').write_text(json.dumps({'CrowdDensity': other}))
                with self.assertRaisesRegex(RuntimeError, 'input graphics profiles'):
                    compare(self.a, self.b)

        def test_summary_errors(self):
            for option in ({'averageFps': 13}, {'minFps': 17}, {'maxFps': math.nan},
                           {'frameNumber': 1000.0}, {'gameVersion': '2.0'}, {'FSR2Enabled': 1},
                           {'benchmarkName': 'menu'}, {'rayTracingEnabled': True}):
                self.write(self.b, **option)
                with self.assertRaises(RuntimeError, msg=option):
                    validate(self.b)

        def test_partial_run(self):
            self.write(self.b, n=500, time=32, averageFps=500 / 32)
            with self.assertRaisesRegex(RuntimeError, 'incomplete'):
                validate(self.b)

        def test_frames_errors(self):
            path = self.a / 'frames.csv'
            text = path.read_text()
            for broken in (text.replace('999, ', '998, '), text.rsplit('999, ', 1)[0],
                           text.replace('64.03', 'nan', 1), text.replace('64.03', '65')):
                path.write_text(broken)
                with self.assertRaises(RuntimeError):
                    validate(self.a)

    unittest.main(argv=[sys.argv[0]])
