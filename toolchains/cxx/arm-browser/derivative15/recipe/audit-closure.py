#!/usr/bin/env python3
"""Read-only artifact/config audit; evidence is not an acceptance declaration."""
import argparse
import collections
import hashlib
import json
import os
from pathlib import Path
import shlex
import socket
import subprocess
import tempfile


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def archive_members(path):
    """Hash actual regular archive payloads; retain duplicate names/order."""
    rows, strings = [], b''
    with path.open('rb') as stream:
        assert stream.read(8) == b'!<arch>\n', 'thin/nonregular archive prohibited'
        while True:
            header = stream.read(60)
            if not header:
                break
            assert len(header) == 60 and header[58:60] == b'`\n', 'invalid ar header'
            size = int(header[48:58]); data = stream.read(size)
            assert len(data) == size, 'truncated ar member'
            if size % 2:
                stream.read(1)
            name = header[:16].decode().strip()
            if name == '//':
                strings = data
                continue
            if name in ('/', '/SYM64/'):
                continue
            if name.startswith('#1/'):
                length = int(name[3:]); name = data[:length].rstrip(b'\0').decode(); data = data[length:]
            elif name.startswith('/'):
                name = strings[int(name[1:]):].split(b'/\n', 1)[0].decode()
            else:
                name = name.removesuffix('/')
            if name.startswith('__' + '.SYMDEF'):
                continue
            rows.append(dict(ordinal=len(rows), name=name, bytes=len(data), sha256=hashlib.sha256(data).hexdigest(), elf=data.startswith(b'\x7fELF')))
    return rows


def compile_issues(argv, arm_isa, normal):
    isa_flag = "-march=" + arm_isa
    issues = []
    if not any(a == '--target=aarch64-unknown-aluminos' or a == '-target' and i + 1 < len(argv) and argv[i + 1] == 'aarch64-unknown-aluminos' for i, a in enumerate(argv)):
        issues.append('missing-target-triple')
    for flag in (isa_flag, '-mtp=el1', '-mno-outline-atomics', '-ftls-model=local-exec'):
        if flag not in argv:
            issues.append('missing-' + flag)
    strict = '-mstrict-align' in argv
    if strict != (normal == '0'):
        issues.append('mixed-alignment-policy')
    if '-mno-strict-align' in argv and normal == '0':
        issues.append('conflicting-alignment-policy')
    if normal == '1' and '-mno-strict-align' not in argv:
        issues.append('missing-explicit-normal-policy')
    # Reject conflicting ISA/target settings, opaque compiler configs and
    # response files. PCH and -mrelax-all forwarding are valid existing inputs.
    overrides = [a for a in argv if a.startswith(('-march', '-mcpu', '-mattr', '-target-feature', '-target-cpu', '--config', '@')) and a != isa_flag]
    overrides += [a for a in argv if a.startswith(('-mtp=', '-ftls-model=', '--target=')) and a not in ('-mtp=el1', '-ftls-model=local-exec', '--target=aarch64-unknown-aluminos')]
    overrides += [a for i, a in enumerate(argv) if a == '-moutline-atomics' or a in ('-target', '--target') and (i + 1 >= len(argv) or argv[i + 1] != 'aarch64-unknown-aluminos')]
    if overrides:
        issues.append('requires-explicit-isa-review:' + ','.join(overrides))
    return issues

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('prepared_root', type=Path)
    args = parser.parse_args()
    if socket.gethostname().split('.')[0] != 'spark-a862':
        parser.error('Spark2 only')
    root = args.prepared_root.resolve(strict=True)
    for protected in ('/home/crab/Projects/AluminOS', '/home/crab/Projects/AluminOS-cxx-entry', '/home/crab/Projects/AluminOS-cxx-arm'):
        if root.is_relative_to(Path(protected)):
            parser.error('historical/source workspace prohibited')
    work = root / 'work'
    assert work.resolve() == work, 'work escapes prepared root'
    state = root / 'closure-build'
    manifest_path = state / 'archive-manifest.json'
    manifest = json.loads(manifest_path.read_text())
    policy_path = state / 'build-policy.json'
    policy = json.loads(policy_path.read_text())
    arm_isa = policy['arm_isa']
    assert arm_isa in ('armv8-a', 'armv8-a+lse'), 'unknown ARM ISA policy'
    isa_flag = '-march=' + arm_isa
    normal = policy['normal_ram']
    assert normal in ('0', '1'), 'unknown policy'
    llvm = work / 'host/usr/lib/llvm-19/bin'
    ar, readelf, clang = (llvm / name for name in ('llvm-ar', 'llvm-readelf', 'clang'))
    for tool in (ar, readelf, clang):
        assert tool.is_file(), tool
    audit = root / 'closure-audit'
    audit.mkdir(exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix='attempt.', dir=audit))
    env = dict(os.environ, LD_LIBRARY_PATH=str(work / 'host/usr/lib/aarch64-linux-gnu'))
    failures, uncovered = [], []
    invocation = 0

    def run(argv):
        nonlocal invocation
        invocation += 1
        result = subprocess.run(list(map(str, argv)), env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        stem = out / f'command-{invocation:04}'
        stem.with_suffix('.json').write_text(json.dumps(dict(argv=list(map(str, argv)), status=result.returncode), indent=2) + '\n')
        stem.with_suffix('.log').write_bytes(result.stdout)
        if result.returncode:
            failures.append(dict(kind='tool-failure', command=str(stem)))
        return result.stdout.decode(errors='replace')

    version = run([clang, '--version'])
    if '19.1.1' not in version:
        failures.append(dict(kind='compiler-version', actual=version))
    provenance = dict(policy=policy, manifest_sha256=digest(manifest_path), audit_tool_sha256=digest(Path(__file__)), tools={p.name: digest(p) for p in (ar, readelf, clang)}, clang_version=version)
    # llvm-ar prints duplicate names too. Preserve ordinals and never silently
    # collapse duplicate members into a dictionary keyed by basename.
    archives = []
    directory = Path(manifest['directory']).resolve(strict=True)
    assert directory.is_relative_to(state), 'archive directory escapes build evidence'
    names = [r['name'] for r in manifest['archives']]
    assert len(names) == 76 and len(set(names)) == 76, 'expected 76 unique archives'
    member_names = collections.Counter()
    for row in manifest['archives']:
        path = directory / row['name']
        actual = digest(path)
        if actual != row['sha256']:
            failures.append(dict(kind='artifact-hash-mismatch', artifact=str(path)))
        members = run([ar, 't', path]).splitlines()
        payloads = archive_members(path)
        if members != [r['name'] for r in payloads]:
            failures.append(dict(kind='archive-parser-inventory-mismatch', archive=row['name']))
        for member in payloads:
            if not member['elf']:
                failures.append(dict(kind='unexpected-non-elf-member', archive=row['name'], member=member['name']))
        if not members:
            failures.append(dict(kind='empty-archive', artifact=str(path)))
        # readelf understands ar directly and reports each ELF member separately.
        headers = run([readelf, '--file-header', path])
        files = []
        for section in headers.split('File: ')[1:]:
            first, _, rest = section.partition('\n')
            machine = next((line.split(':', 1)[1].strip() for line in rest.splitlines() if line.strip().startswith('Machine:')), None)
            files.append(dict(file=first.strip(), machine=machine))
            if machine != 'AArch64':
                failures.append(dict(kind='wrong-machine', archive=row['name'], file=first.strip(), machine=machine))
        if len(files) != len(members):
            failures.append(dict(kind='non-elf-or-unreported-member', archive=row['name'], ar_members=len(members), elf_headers=len(files)))
        for member in members:
            member_names[Path(member).name] += 1
        archives.append(dict(name=row['name'], source=row['source'], sha256=actual, members=payloads, elf_headers=files))
    bridge = directory / 'allocator-bridge.o'
    bridge_hash = digest(bridge)
    if bridge_hash != manifest['allocator_bridge_sha256']:
        failures.append(dict(kind='bridge-hash-mismatch'))
    bridge_header = run([readelf, '--file-header', bridge])
    if not any(line.strip().startswith('Machine:') and line.split(':', 1)[1].strip() == 'AArch64' for line in bridge_header.splitlines()):
        failures.append(dict(kind='bridge-wrong-machine'))


    commands = []
    output_names = collections.Counter()
    configuration = []
    for build in sorted((work / 'build').iterdir()):
        if not build.is_dir() or not build.name.startswith('aarch64-'):
            continue
        databases = list(build.glob('compile_commands.json'))
        for db in databases:
            configuration.append(dict(path=str(db), sha256=digest(db)))
            for index, row in enumerate(json.loads(db.read_text())):
                argv = row.get('arguments') or shlex.split(row['command'])
                source = str(row['file'])
                # Assembly and configure-only resource steps have a distinct
                # policy. They are inventoried but cannot prove C/C++ coverage.
                suffix = Path(source).suffix
                if suffix not in ('.c', '.cc', '.cpp', '.cxx', '.C', '.c++'):
                    commands.append(dict(database=str(db), index=index, source=source, language_policy='uncovered-non-c-cxx'))
                    continue
                issues = compile_issues(argv, arm_isa, normal)
                if issues:
                    failures.append(dict(kind='compile-policy', database=str(db), index=index, source=source, issues=issues))
                output = row.get('output')
                if not output and '-o' in argv:
                    output = argv[argv.index('-o') + 1]
                if output:
                    output_names[Path(output).name] += 1
                commands.append(dict(database=str(db), index=index, source=source, output=output, strict_align='-mstrict-align' in argv, arm_isa=arm_isa, issues=issues))
        for relative in ('CMakeCache.txt', 'build.ninja', 'args.gn', 'meson-info/intro-buildoptions.json', 'meson-private/cmd_line.txt', 'config.log', 'config.status', 'config.mak', 'ffbuild/config.mak', 'libc-capabilities.cache'):
            p = build / relative
            if p.is_file():
                text = p.read_text(errors='replace')
                policy_lines = [dict(line=i + 1, text=line) for i, line in enumerate(text.splitlines()) if any(flag in line for flag in ('-mstrict-align', '-mno-strict-align', '-mtp=el1', '-march=armv8-a', '-mno-outline-atomics'))]
                # Configuration also contains intentionally strict assembly
                # commands and probe history. Enforce policy on actual C/C++
                # commands above, not by substring over mixed-language files.
                configuration.append(dict(path=str(p), sha256=digest(p), policy_lines=policy_lines))
        if not databases:
            uncovered.append(dict(build=str(build), reason='no compile_commands.json; GN/Make/config hashes do not prove per-TU commands'))
    # Keep direct compilation command evidence, including entry and allocator
    # bridge, but do not pretend basename matching authenticates archive origin.
    extra = []
    for command in sorted((work / 'closure-extra').glob('*.command.json')):
        recorded = json.loads(command.read_text())
        issues = compile_issues(recorded['argv'], arm_isa, normal)
        if issues:
            failures.append(dict(kind='direct-compile-policy', command=str(command), issues=issues))
        extra.append(dict(path=str(command), sha256=digest(command), command=recorded, issues=issues))
    members_without_candidate = [dict(name=name, occurrences=count) for name, count in sorted(member_names.items()) if name not in output_names]
    uncovered.append(dict(reason='archive member-to-command mapping is heuristic and unauthenticated; no complete claim', members_without_candidate=members_without_candidate))
    uncovered.append(dict(reason='GN, handwritten Make/autoconf command coverage, assembly policy and generated ICU/resource provenance require explicit mapping'))
    report = dict(complete=False, accepted=False, arm_isa=arm_isa, normal_ram=normal, failures=failures, uncovered=uncovered, archives=archives, bridge=dict(sha256=bridge_hash), provenance=provenance, configurations=configuration, compile_commands=commands, direct_commands=extra, note='Serial read-only tools; no build, activation or automatic acceptance. Candidate basename matches do not establish coverage.')
    (out / 'audit.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(dict(evidence=str(out), complete=False, failures=len(failures), uncovered=len(uncovered))))
    return 1 if failures else 0


if __name__ == '__main__':
    raise SystemExit(main())
