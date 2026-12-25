#!/usr/bin/env python3
"""Conservative bootstrap source-policy lint, not an architecture proof. Python 3.11+."""
import argparse
import json
import os
import pathlib
import re
import sys
import tomllib

# Only checkout-root output/metadata directories are exempt. The same names
# below source directories may contain ordinary source files or whole crates.
EXCLUDED_ROOTS = {'.git', 'target', '__pycache__', '.venv', 'artifacts', '.cache'}
SOURCE = {'.rs', '.c', '.h', '.s', '.S', '.asm'}
RAW_STR_RE = re.compile(r'(?:br|cr|r)(#*)"')
CHAR_LIT_RE = re.compile(r"'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^'\\\n])'")
ARCH_RE = re.compile(r'\b(target_arch|target_os|target_env|target_vendor|target_pointer_width|target_endian|target_feature|__aarch64__|__x86_64__)\b')
ASM_RE = re.compile(r'\b(asm|global_asm|naked_asm|__asm__)\b')
POSIX_RE = re.compile(r'\b(errno|ioctl|fd|fork)\b')
UNSAFE_RE = re.compile(r'\bunsafe\b')
TRUST_RE = re.compile(r'\btrust\s*\(')


def is_derpl_non_prod(parts, name):
    return (
        'compile_fail' in parts
        or 'tests' in parts
        or name == 'tests.derp'
        or name.endswith('_test.derp')
        or name.endswith('_tests.derp')
    )


def under(path, prefix):
    return path == prefix or path.startswith(prefix.rstrip('/') + '/')


def code_only(text):
    """Mask comments and string/character literals, preserving newlines.

    Handles nested Rust block comments and raw strings. Deliberately not a Rust
    parser: macro expansion, includes and generated sources require review.
    """
    out = []
    i = 0
    while i < len(text):
        end = None
        if text.startswith('//', i):
            end = text.find('\n', i)
            if end < 0:
                end = len(text)
        elif text.startswith('/*', i):
            end, depth = i + 2, 1
            while end < len(text) and depth:
                if text.startswith('/*', end):
                    depth += 1
                    end += 2
                elif text.startswith('*/', end):
                    depth -= 1
                    end += 2
                else:
                    end += 1
        else:
            raw = RAW_STR_RE.match(text, i)
            if raw:
                closing = '"' + raw[1]
                found = text.find(closing, raw.end())
                end = len(text) if found < 0 else found + len(closing)
            elif text[i] == '"':
                end = i + 1
                while end < len(text):
                    if text[end] == '\\':
                        end += 2
                    elif text[end] == '"':
                        end += 1
                        break
                    else:
                        end += 1
            elif text[i] == "'":
                char = CHAR_LIT_RE.match(text, i)
                if char:
                    end = char.end()
        if end is None:
            out.append(text[i])
            i += 1
        else:
            out.append(''.join('\n' if c == '\n' else ' ' for c in text[i:end]))
            i = end
    return ''.join(out)


def milestone(value):
    if not isinstance(value, str) or not re.fullmatch(r'M[0-7]', value):
        raise ValueError(f'invalid milestone: {value!r}')
    return int(value[1:])


def dependencies(data):
    for key, value in data.items():
        if key in {'dependencies', 'dev-dependencies', 'build-dependencies'}:
            yield from value.items()
        elif isinstance(value, dict):
            yield from dependencies(value)


def check(root):
    errors = []
    policy = tomllib.loads((root / 'arch/layers.toml').read_text())
    budget = tomllib.loads((root / 'unsafe_budget.toml').read_text())
    blocks = re.findall(r'^```json\s*\n(.*?)^```\s*$', (root / 'HACKS.md').read_text(), re.M | re.S)
    if len(blocks) != 1:
        raise ValueError('HACKS.md must contain exactly one JSON ledger')
    ledger = json.loads(blocks[0])
    if any(d['version'] != 1 for d in (policy, budget, ledger)):
        raise ValueError('unsupported policy version')
    stage = milestone(policy['current_milestone'])
    ids = set()
    for hack in ledger['hacks']:
        for key in ('id', 'what', 'why', 'invariants', 'expires', 'removal', 'adr'):
            if not hack.get(key):
                raise ValueError(f'hack missing {key}')
        if hack['id'] in ids:
            raise ValueError('duplicate hack id')
        ids.add(hack['id'])
        if not (root / hack['adr']).is_file():
            errors.append(f"{hack['id']}: missing ADR")
        if milestone(hack['expires']) <= stage:
            errors.append(f"{hack['id']}: expired at {hack['expires']} (current {policy['current_milestone']})")
    vendors = policy.get('vendor', [])
    for vendor in vendors:
        provenance = (root / vendor['provenance']).read_text()
        if not re.fullmatch('[0-9a-f]{40}', vendor['revision']):
            raise ValueError('vendor revision must be a pinned commit')
        if vendor['revision'] not in provenance or vendor['upstream'] not in provenance:
            errors.append(f"{vendor['path']}: provenance lacks pinned upstream/revision")
        if not (root / vendor['license']).is_file():
            errors.append(f"{vendor['path']}: missing vendor license")
    root_cargo = root / 'Cargo.toml'
    root_manifest = tomllib.loads(root_cargo.read_text()) if root_cargo.is_file() else {}
    workspace_deps = root_manifest.get('workspace', {}).get('dependencies', {})
    for layer in policy["layer"]:
        if not (root / layer["path"]).is_dir():
            errors.append(f"{layer['path']}: stale architecture layer")
    files = []
    for base, directories, names in os.walk(root, followlinks=False):
        if pathlib.Path(base) == root:
            directories[:] = [name for name in directories if name not in EXCLUDED_ROOTS]
        elif (pathlib.Path(base) / 'Cargo.toml').is_file():
            # Standalone crates generate their own Cargo target directory.
            # Do not ignore arbitrary nested source directories named target:
            # require Cargo's cache marker at the actual crate output root.
            cache = pathlib.Path(base) / 'target'
            marker = cache / 'CACHEDIR.TAG'
            if marker.is_file() and marker.read_text(errors='replace').startswith('Signature: 8a477f597d28d172789f06886806bc55'):
                directories[:] = [name for name in directories if name != 'target']
        files.extend(pathlib.Path(base) / name for name in names
                     if (pathlib.Path(base) / name).is_file()
                     and (pathlib.Path(base) != root or name not in EXCLUDED_ROOTS))
    files.sort()
    derpl_trust_budget = budget.get('derpl_trust', {})
    if not isinstance(derpl_trust_budget, dict):
        raise ValueError('invalid derpl_trust budget section')
    seen = set()
    seen_derpl = set()
    for file in files:
        rel = file.relative_to(root).as_posix()
        vendor = any(under(rel, v['path']) for v in vendors)
        if 'vendor' in file.relative_to(root).parts and file.suffix in SOURCE and not vendor:
            errors.append(f'{rel}: unregistered vendor source')
        if vendor:
            continue
        host = any(under(rel, p) for p in policy['host_paths'])
        platform = any(under(rel, p) for p in ('arch/aarch64', 'arch/x86_64', 'board'))
        if file.suffix in SOURCE:
            code = code_only(file.read_text())
            if not (host or platform):
                if ARCH_RE.search(code):
                    errors.append(f'{rel}: architecture dispatch outside arch/board/host tooling')
                if file.suffix in {'.s', '.S', '.asm'} or ASM_RE.search(code):
                    errors.append(f'{rel}: assembly outside arch/board/host tooling')
            if any(under(rel, p) for p in ('kernel', 'ui', 'system')) and not host:
                if POSIX_RE.search(code):
                    errors.append(f'{rel}: POSIX identifier outside personality')
            if file.suffix == '.rs':
                seen.add(rel)
                count = len(UNSAFE_RE.findall(code))
                limit = budget['budget'].get(rel, 0)
                if type(limit) is not int or limit < 0:
                    raise ValueError(f'{rel}: invalid unsafe budget')
                if count > limit:
                    errors.append(f'{rel}: unsafe budget exceeded: {count} > {limit}')
            if rel in {'kernel/src/win64_runtime.rs', 'kernel/src/personality_threads.rs'}:
                # Reject cached `let <id> = ...homes().current()` bindings that
                # outlive a loop containing wait/yield_now/join (migratable safety).
                lines = code.splitlines()
                for idx, line in enumerate(lines):
                    m = re.search(r'\blet\s+([a-zA-Z_][a-zA-Z0-9_]*)\s*=.*homes\(\)\.current\(\)', line)
                    if not m:
                        continue
                    var = m.group(1)
                    body = []
                    for follow in lines[idx + 1:idx + 80]:
                        if re.match(r'^(pub(\([^)]*\))?\s+)?(unsafe\s+)?(extern\s+"[^"]+"\s+)?fn\b', follow):
                            break
                        body.append(follow)
                    window = '\n'.join(body)
                    if re.search(r'\b(loop|while)\b', window) and re.search(
                        rf'\b(win64_home_wait|{var}\.(wait|yield_now|join))\b', window
                    ):
                        loop_pos = re.search(r'\b(loop|while)\b', window).start()
                        after_loop = window[loop_pos:]
                        if re.search(rf'(?<!\w)\*?{var}(?!\w)', after_loop):
                            errors.append(
                                f'{rel}:{idx + 1}: cached homes().current() binding `{var}` reused across wait/yield loop'
                            )
        if file.suffix == '.derp' and not is_derpl_non_prod(file.relative_to(root).parts, file.name):
            seen_derpl.add(rel)
            code = code_only(file.read_text())
            count = len(TRUST_RE.findall(code))
            limit = derpl_trust_budget.get(rel, 0)
            if type(limit) is not int or limit < 0:
                raise ValueError(f'{rel}: invalid DerpL trust budget')
            if count > limit:
                errors.append(f'{rel}: DerpL trust budget exceeded: {count} > {limit}')
        if file.name == 'Cargo.toml':
            manifest = tomllib.loads(file.read_text())
            if 'package' not in manifest:
                continue
            crate = file.parent.relative_to(root).as_posix()
            layer = next((p for p in policy['layer'] if p['path'] == crate), None)
            if layer is None:
                errors.append(f'{rel}: unregistered layer')
                continue
            for alias, spec in dependencies({key: value for key, value in manifest.items() if key != 'workspace'}):
                path_base = file.parent
                if isinstance(spec, dict) and spec.get('workspace') is True:
                    ws_spec = workspace_deps.get(alias)
                    if ws_spec is None:
                        errors.append(f'{rel}: unknown workspace dependency {alias}')
                        continue
                    if 'path' not in spec:
                        path_base = root
                    inherited = ws_spec if isinstance(ws_spec, dict) else {'version': ws_spec}
                    spec = inherited | {key: value for key, value in spec.items() if key != 'workspace'}
                name = spec.get('package', alias) if isinstance(spec, dict) else alias
                if not host and not under(crate, 'personality') and name in {'serde', 'serde_json', 'bincode', 'postcard', 'rmp-serde'}:
                    errors.append(f'{rel}: native serialization dependency {name}')
                dep = name
                if isinstance(spec, dict) and 'path' in spec:
                    dep = (path_base / spec['path']).resolve().relative_to(root).as_posix()
                if dep not in layer['allow']:
                    errors.append(f'{rel}: forbidden layer dependency {dep}')
    for stale in budget['budget'].keys() - seen:
        errors.append(f'{stale}: stale unsafe budget entry')
    for stale in derpl_trust_budget.keys() - seen_derpl:
        errors.append(f'{stale}: stale DerpL trust budget entry')
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=pathlib.Path, default=pathlib.Path(__file__).resolve().parent.parent)
    args = parser.parse_args()
    try:
        errors = check(args.root.resolve())
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f'arch-check: policy configuration error: {error}', file=sys.stderr)
        return 1
    for error in errors:
        print(f'arch-check: {error}', file=sys.stderr)
    if errors:
        return 1
    print('arch-check: bootstrap source policy passed (not a runtime architecture audit)')
    return 0


if __name__ == '__main__':
    sys.exit(main())
