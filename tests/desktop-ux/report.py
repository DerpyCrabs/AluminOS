"""Read-only baseline reduction. Raw runs remain authoritative and unchanged."""
import argparse
import hashlib
import json
from pathlib import Path
import statistics

import metrics
import oracle


def load(path):
    return json.loads(path.read_text())


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]


def action_results(records):
    """Retain incomplete actions; never replace a blocked action with a latency."""
    latest = {}
    for row in records:
        identity = row['action_id']
        if identity in latest and latest[identity].get('phase') == 'finished':
            raise ValueError('duplicate or regressed terminal action')
        latest[identity] = row
    result = []
    for row in latest.values():
        passed = row.get('phase') == 'finished' and row.get('status') == 'passed'
        upper = row.get('action_to_content_upper_ms') if passed else None
        if passed and (upper is None or upper < 0):
            raise ValueError('passed action without valid timing')
        result.append({'action_id': row['action_id'], 'name': row['name'],
                       'view': row.get('view'),
                       'status': row.get('status', 'incomplete'),
                       'content_upper_ms': upper, 'error': row.get('error')})
    return result


def stage_resources(stages, samples, tick_rate):
    result = []
    for stage in stages:
        selected = [row for row in samples if stage.get('started_ns', 0) <=
                    row['monotonic_ns'] <= stage.get('finished_ns', -1)]
        item = {'stage': stage['stage'], 'samples': len(selected)}
        if selected:
            item['peak_qemu_rss_bytes'] = max(row['process']['rss_bytes'] for row in selected)
        if len(selected) >= 2:
            item['sample_interval_seconds'] = (selected[-1]['monotonic_ns'] - selected[0]['monotonic_ns']) / 1e9
            item['qemu_cpu_percent'] = metrics.utilization(selected[0], selected[-1], tick_rate)
        result.append(item)
    return result


def summarize(directory):
    directory = Path(directory)
    raw_path = directory / 'vm/flow/result.json'
    raw = load(raw_path)
    serial_path = directory / 'vm/serial.log'
    serial = serial_path.read_text(errors='replace')
    classified = oracle.classify_run(raw, serial)
    actions = action_results(rows(directory / 'vm/flow/actions.jsonl'))
    metric_file = next((path for path in (directory / 'host-metrics.jsonl',
                                         directory / 'vm/metrics.jsonl') if path.exists()), None)
    accounting = {}
    phase_accounting = []
    if metric_file:
        entries = rows(metric_file)
        metadata = next(row for row in entries if row.get('kind') == 'metadata')
        samples = [row for row in entries if 'process' in row]
        accounting = load(metric_file.with_suffix('.summary.json'))
        costs = [row['probe_read_ns'] / 1e6 for row in samples]
        if costs:
            accounting['median_probe_read_ms'] = statistics.median(costs)
            accounting['total_probe_read_ms'] = sum(costs)
        accounting['probe_cost_scope'] = 'proc read wall duration, including scheduling delay; excludes JSON/file writes'
        phase_accounting = stage_resources(raw['stages'], samples, metadata['ticks_per_second'])
    display = load(directory / 'vm/display-preflight/mode.json')
    expected = display.get('requested')
    display_valid = bool(display.get('ready')) and all(display.get(key) == expected for key in
                                                       ('actual', 'output_mode', 'shell_viewport'))
    cleanup = load(directory / 'vm/cleanup.json')
    return {'schema': 1, 'directory': str(directory.resolve()), 'target': raw['target'],
            'source_receipts': {str(path.relative_to(directory)): hashlib.sha256(path.read_bytes()).hexdigest()
                                for path in (raw_path, serial_path, directory / 'vm/flow/actions.jsonl')},
            'guest_verdict': classified['overall_verdict'], 'guest_fatal': classified['guest_fatal'],
            'display_qualified': display_valid, 'display': display,
            'stages': classified['stages'], 'actions': actions,
            'qemu_accounting': accounting, 'stage_accounting': phase_accounting,
            'observer_wall_ms': raw.get('sampling_totals_ms', {}),
            'host_qemu_cleanup_raw': cleanup,
            'interpretation': [
                'Action times are upper bounds to the first independently qualified sample, not exact latency.',
                'Captures are at least one second apart; short operations can complete between samples.',
                'Host RSS includes guest RAM and QEMU overhead; it is not a live guest heap or leak measurement.',
                'A live QEMU process and acknowledged quit do not override a guest fatal marker.',
                'Aggregate CPU can include post-fatal waiting; use known-healthy stage intervals for that case.',
                'Different native archives/profile instrumentation prevent a cross-architecture speed ranking.',
                'A passed stage does not imply acceptance of unattempted edits or other workflows.'
            ]}


def markdown(reports):
    output = ['# Desktop UX baseline — derived observations', '',
              'Raw runs are preserved. Times are sampled upper bounds; targets use different native/profile inputs.', '']
    for report in reports:
        accounting = report['qemu_accounting']
        output += [f"## {report['target']}: {Path(report['directory']).name}", '',
                   f"Guest verdict: **{report['guest_verdict']}**. Display qualified: {report['display_qualified']}.", '']
        if report['guest_fatal']:
            fatal = report['guest_fatal']
            output += [f"Fatal: `{fatal['marker']}` at normalized serial character offset {fatal['serial_offset']}.", '']
        if accounting:
            output += [f"QEMU aggregate CPU: {accounting.get('process_cpu_percent', 0):.2f}% of one CPU; "
                       f"peak host RSS: {accounting.get('peak_rss_bytes', 0) / 2**30:.2f} GiB. "
                       'Aggregate includes the entire observation window.', '']
        output += ['| Stage | Derived outcome |', '|---|---|']
        output += [f"| {stage['stage']} | {stage['status']} |" for stage in report['stages']]
        output += ['', '| Action | First qualified content, upper bound |', '|---|---:|']
        output += [f"| {row['name']} (view {row['view']}) | {row['content_upper_ms']/1000:.3f} s |"
                   for row in report['actions'] if row['status'] == 'passed']
        output += ['', f"Raw evidence: `{report['directory']}`", '']
    output += ['## Interpretation', ''] + ['- ' + text for text in reports[0]['interpretation']]
    return '\n'.join(output) + '\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('runs', nargs='+', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    reports = [summarize(path) for path in args.runs]
    (args.output / 'report.json').write_text(json.dumps(reports, indent=2) + '\n')
    (args.output / 'report.md').write_text(markdown(reports))


if __name__ == '__main__':
    main()
