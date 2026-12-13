#!/usr/bin/env python3
"""Index retained evidence without launching or contacting a guest."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def atomic_json(path, value):
    with tempfile.NamedTemporaryFile(mode='w', dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        json.dump(value, stream, ensure_ascii=False, indent=2)
        stream.write('\n')
    try:
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def read_json(path):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None


def tail(path, limit=65536):
    if not path.is_file(): return {'text': '', 'truncated': False}
    with path.open('rb') as stream:
        size = path.stat().st_size
        stream.seek(max(0, size-limit))
        data = stream.read(limit)
    return {'text': data.decode(errors='replace'), 'truncated': size > limit}


def extract_fault_pcs(text):
    pcs = {}
    fields = r'\b(?:rip|pc)\s*=\s*(0x[0-9a-f]+)|\bbacktrace\s*=([^\n]*)'
    for match in re.finditer(fields, text, re.IGNORECASE):
        addresses = [match[1]] if match[1] else re.findall(r'\b0x[0-9a-f]+\b', match[2], re.IGNORECASE)
        for address in addresses:
            pcs[address.lower()] = None
            if len(pcs) == 64:
                return list(pcs)
    return list(pcs)


def symbolize_pcs(pcs, kernel_elf):
    if not kernel_elf or not pcs:
        return {}
    llvm = shutil.which('llvm-symbolizer')
    tool = llvm or shutil.which('addr2line')
    if not tool:
        return {}
    results = {}
    for pc in pcs:
        args = ['--obj', str(kernel_elf)] if llvm else ['-f', '-C', '-e', str(kernel_elf)]
        try:
            result = subprocess.run([tool, *args, pc], capture_output=True, text=True, errors='replace')
        except OSError:
            break
        lines = result.stdout.strip().splitlines()
        if result.returncode == 0 and any(line and not line.startswith('??') for line in lines):
            results[pc] = ' '.join(lines)
    return results


def summarize(evidence, runner, remote, exit_code, kernel_elf=None):
    evidence = Path(evidence).resolve()
    session = tail(evidence/'session.log')
    latest = read_json(evidence.parent/'latest.json')
    previous_path = latest.get('summary') if isinstance(latest, dict) else None
    if previous_path == str(evidence/'summary.json'):
        existing = read_json(evidence/'summary.json')
        previous_path = existing.get('previous_summary') if isinstance(existing, dict) else None
    previous = read_json(Path(previous_path)) if previous_path else None
    prior_manifests = {}
    if isinstance(previous, dict):
        for invocation in previous.get('invocations', []):
            if not isinstance(invocation, dict) or not isinstance(invocation.get('source_manifest'), str): continue
            command = json.dumps(invocation.get('requested_command'))
            prior_manifests[command] = read_json(Path(invocation['source_manifest']))
    invocations = []
    for invocation in sorted((evidence/'logs').glob('run-*')):
        # VFIO writes an aggregate 'passed' at the root and a 'success'
        # for each cycle. A flat system VM writes its own 'success' at root.
        guest_paths = {p.parent for name in ('qmp.jsonl', 'outcome.json') for p in invocation.glob('*/'+name)}
        root_outcome = read_json(invocation/'outcome.json')
        aggregate = isinstance(root_outcome, dict) and 'passed' in root_outcome and 'success' not in root_outcome
        if (invocation/'qmp.jsonl').exists() or ((invocation/'outcome.json').exists() and not aggregate):
            guest_paths.add(invocation)
        guests = []
        for directory in sorted(guest_paths):
            outcome = read_json(directory/'outcome.json')
            if not isinstance(outcome, dict): outcome = None
            result = tail(directory/'result.txt')['text']
            qmp = tail(directory/'qmp.jsonl')
            events = []
            for line in qmp['text'].splitlines():
                try:
                    event = json.loads(line)
                    if isinstance(event, dict) and any(key in event for key in ('event', 'error', 'host-command')):
                        events.append(event)
                except ValueError:
                    continue
            serial = tail(directory/'serial.log')
            markers = [line for line in serial['text'].splitlines() if 'AluminOS:' in line]
            artifacts = {str(p.relative_to(directory)): {'path':str(p), 'bytes':p.stat().st_size}
                         for p in sorted(directory.rglob('*')) if p.is_file() and not p.is_symlink()}
            failure_state = read_json(directory/'failure-state.json')
            if not isinstance(failure_state, dict): failure_state = None
            relative = directory.relative_to(invocation)
            remote_guest = f'{remote}/target/xtask/logs/{invocation.name}'
            if relative.parts:
                remote_guest += '/' + str(relative)
            guests.append({
                'directory': str(directory), 'remote_directory': remote_guest,
                'outcome': outcome,
                'image_identity': outcome.get('image_identity') if outcome else None,
                'verification_complete': outcome is not None and outcome.get('success') is True,
                'result': result, 'acceptance_note': tail(directory/'diagnostic-outcome.txt')['text'],
                'timings': read_json(directory/'timings.json'),
                'failure_state': failure_state, 'serial_tail': serial,
                'guest_markers': markers[-40:], 'qmp_tail_events': events[-20:], 'qmp_tail_truncated': qmp['truncated'],
                'stderr_tail': tail(directory/'qemu.stderr.log'), 'artifacts': artifacts,
            })
        requested = read_json(invocation/'requested-command.json')
        before = prior_manifests.get(json.dumps(requested))
        current = read_json(invocation/'source-manifest.json')
        changes = None
        if isinstance(before, dict) and isinstance(current, dict):
            old, new = before.get('files', {}), current.get('files', {})
            if not isinstance(old, dict): old = {}
            if not isinstance(new, dict): new = {}
            changes = {'added': sorted(new.keys() - old.keys()), 'removed': sorted(old.keys() - new.keys()),
                       'changed': sorted(name for name in old.keys() & new.keys() if old[name] != new[name])}
        invocations.append({
            'directory': str(invocation), 'remote_directory': f'{remote}/target/xtask/logs/{invocation.name}',
            'aggregate_outcome': root_outcome if aggregate else None,
            'requested_command': requested, 'source_changes_since_previous_matching_command': changes,
            'timings': read_json(invocation/'timings.json'), 'host_result': tail(invocation/'host-result.txt')['text'],
            'source_manifest': str(invocation/'source-manifest.json'),
            'build_artifacts_remote': f'{remote}/target/xtask/logs/{invocation.name}/build', 'guests': guests,
        })
    any_guest_failed = any(not g['verification_complete'] and g['outcome'] is not None
                           for inv in invocations for g in inv['guests'])
    failures = []
    if exit_code != 0 or any_guest_failed:
        failures = [line for line in session['text'].splitlines()
                    if re.search(r'(^xtask:|^Error:|error\[|error:|panicked at|Traceback|AssertionError|ValueError|command failed|QMP/process error)', line)]
    if exit_code != 0 and not failures:
        failures = [line for line in session['text'].splitlines() if line.strip()][-20:]
    texts = [session['text']]
    texts.extend(g['serial_tail']['text'] for inv in invocations for g in inv['guests'])
    fault_pcs = extract_fault_pcs('\n'.join(texts))
    symbolized = symbolize_pcs(fault_pcs, kernel_elf)
    summary = {'version': 1, 'runner': runner, 'exit_code': exit_code, 'command_succeeded': exit_code == 0,
               'evidence': str(evidence), 'previous_summary': previous_path, 'session_log': str(evidence/'session.log'),
               'fault_pcs': fault_pcs, 'symbolized_faults': symbolized,
               'session_tail': session, 'error_lines': failures[-30:], 'invocations': invocations}
    atomic_json(evidence/'summary.json', summary)
    lines = [f'# {runner}: command {"succeeded" if exit_code == 0 else "failed"} (exit {exit_code})', '',
             f'- Machine-readable report: [summary.json]({evidence}/summary.json)',
             f'- Complete command/build/validator output: [session.log]({evidence}/session.log)', '']
    if previous_path: lines += [f'Previous report: [summary.json]({previous_path})', '']
    if failures: lines += ['## Error context', '', '```text', *failures[-15:], '```', '']
    if symbolized:
        lines += ['## Symbolized fault PCs', '', '```text',
                  *(f'{pc} {symbol}' for pc, symbol in symbolized.items()), '```', '']
    for invocation in invocations:
        lines += [f'## {Path(invocation["directory"]).name}', '',
                  f'Remote artifacts: `{runner}:{invocation["build_artifacts_remote"]}`', '']
        for guest in invocation['guests']:
            outcome = guest['outcome']
            status = ('verified' if guest['verification_complete'] else 'failed' if outcome else 'incomplete / legacy evidence')
            lines += [f'### {Path(guest["directory"]).name}: {status}', '']
            if outcome and outcome.get('error'): lines += [str(outcome['error']), '']
            if guest['failure_state']:
                state = guest['failure_state']
                lines += [f'VM failure: {state.get("reason")}; QMP stage {state.get("qmp_stage")}; pending command `{state.get("pending_command")}`.', '']
            if guest['acceptance_note']: lines += [guest['acceptance_note'].strip(), '']
            for name in ('outcome.json','validation.json','timings.json','serial.log','serial-events.jsonl','qmp.jsonl','qemu.stderr.log','failure-state.json','display.ppm','command.txt'):
                if name in guest['artifacts']: lines += [f'- [{name}]({guest["artifacts"][name]["path"]})']
            lines += ['']
    lines += ['Inspect these saved files before rerunning the guest. A guest TEST PASS or an intermediate',
              'result.txt alone does not establish completion of host validation. Diagnostic acceptance',
              'notes remain independent of successful harness execution.', '']
    (evidence/'summary.md').write_text('\n'.join(lines))
    atomic_json(evidence.parent/'latest.json', {'summary': str(evidence/'summary.json'), 'report':str(evidence/'summary.md'),
                                               'exit_code': exit_code, 'runner': runner})
    return summary


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('evidence', type=Path)
    parser.add_argument('--runner', required=True)
    parser.add_argument('--remote', required=True)
    parser.add_argument('--exit-code', required=True, type=int)
    parser.add_argument('--kernel-elf', type=Path)
    args = parser.parse_args()
    summarize(args.evidence, args.runner, args.remote, args.exit_code, args.kernel_elf)
    print(f'Report: {args.evidence.resolve()}/summary.md')
