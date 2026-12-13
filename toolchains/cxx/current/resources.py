#!/usr/bin/env python3
"""Build the native resource tar from authenticated current upstream inputs."""
import argparse
import fcntl
import hashlib
import io
import json
import os
from html.parser import HTMLParser
from pathlib import Path, PurePosixPath
import tarfile
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
LIMIT = 32 * 1024 * 1024


def digest(data):
    return hashlib.sha256(data).hexdigest()


def checked(path, expected):
    data = path.read_bytes()
    if digest(data) != expected:
        raise ValueError('Resource input digest mismatch: ' + str(path))
    return data


def upstream(archive, expected):
    files = {}
    with tarfile.open(fileobj=io.BytesIO(checked(archive, expected))) as source:
        for member in source:
            parts = PurePosixPath(member.name).parts
            if len(parts) < 2:
                continue
            relative = '/'.join(parts[1:])
            if relative.startswith('Base/res/'):
                name = 'res/' + relative[len('Base/res/'):]
            elif relative.startswith('WebCompat/') and relative.endswith('.json'):
                name = 'res/ladybird/site-compatibility/' + relative[len('WebCompat/'):]
            elif relative == 'LICENSE':
                name = 'licenses/ladybird.LICENSE'
            else:
                continue
            if member.isdir():
                continue
            if name.startswith('res/ladybird/about-pages/derpbird-assets/') or name in (
                    'res/ladybird/about-pages/derpbird.html', 'res/ladybird/about-pages/derpbird-chooser.html'):
                continue
            if not member.isfile() or '..' in parts or name in files:
                raise ValueError('Invalid upstream resource: ' + member.name)
            files[name] = source.extractfile(member).read()
    if 'licenses/ladybird.LICENSE' not in files:
        raise ValueError('Missing upstream license')
    return files


def derpbird_resources(archive, expected):
    files = {}
    prefixes = {
        'native/Resources/': 'res/ladybird/derpbird/',
        'third_party/ublock-resources/': 'res/ladybird/ublock-resources/',
    }
    with tarfile.open(fileobj=io.BytesIO(checked(archive, expected))) as source:
        for member in source:
            parts = PurePosixPath(member.name).parts
            relative = '/'.join(parts[1:])
            if member.isdir():
                continue
            for prefix, destination in prefixes.items():
                if relative.startswith(prefix):
                    name = destination + relative[len(prefix):]
                    if not member.isfile() or '..' in parts or name in files:
                        raise ValueError('Invalid DerpBird resource: ' + member.name)
                    files[name] = source.extractfile(member).read()
    files['res/ladybird/templates/derpbird-click-to-load.html'] = files[
        'res/ladybird/derpbird/DerpBirdClickToLoad.html']
    return files


class ChromeEntry(HTMLParser):
    def __init__(self):
        super().__init__()
        self.assets = set()
        self.has_module = False

    def handle_starttag(self, tag, attrs):
        attributes = dict(attrs)
        reference = attributes.get('src' if tag == 'script' else 'href')
        if tag in ('script', 'link') and reference and reference.startswith('./assets/'):
            self.assets.add(reference.removeprefix('./assets/'))
            if tag == 'script' and attributes.get('type') == 'module':
                self.has_module = True


def chrome_bundle(dist):
    destination = 'res/ladybird/about-pages/'
    assets = {destination + 'derpbird-assets/' + path.name: path.read_bytes()
              for path in (dist/'assets').iterdir() if path.is_file() and path.suffix != '.map'}
    for entry, name in [('index.html', 'derpbird.html'), ('chooser.html', 'derpbird-chooser.html')]:
        html = (dist/entry).read_text()
        page = ChromeEntry()
        page.feed(html)
        page.close()
        if not page.has_module:
            raise ValueError(f'Missing module entry in {entry}')
        for asset in page.assets:
            if destination + 'derpbird-assets/' + asset not in assets:
                raise ValueError(f'{entry} references missing asset {asset}')
        assets[destination + name] = html.replace(
            './assets/', 'resource://ladybird/about-pages/derpbird-assets/').encode()
    return assets


def build_bun():
    for directory in os.get_exec_path():
        bun = Path(directory) / 'bun'
        if not bun.is_file() or not os.access(bun, os.X_OK):
            continue
        version = subprocess.check_output([bun, '--version'], text=True).strip()
        if tuple(map(int, version.split('.')[:2])) >= (1, 4):
            return bun
    else:
        raise ValueError('Web UI bun.lock requires Bun 1.4 or newer')


def desktop_bundle(dist):
    prefix = 'res/ladybird/desktop/'
    files = {path.relative_to(dist).as_posix(): path.read_bytes()
             for path in dist.rglob('*') if path.is_file()
             and path.suffix not in {'.desktop', '.map'}}
    for entry in ('index.html', 'group.html'):
        page = ChromeEntry()
        page.feed(files[entry].decode())
        page.close()
        if not page.has_module or any('assets/' + asset not in files for asset in page.assets):
            raise ValueError(f'Incomplete DerpEcosystem entry {entry}')
    return {prefix + name: data for name, data in files.items()}


def checkout_sources(stage, names):
    for line in (HERE/'desktop-sources.lock').read_text().splitlines():
        revision, name, url = line.split()
        if name not in names:
            continue
        dest = stage/name
        dest.mkdir(parents=True, exist_ok=True)
        local = ROOT.parent/name
        pinned = ROOT/'target/desktop-sources'/f'{revision}.git'
        remote = pinned if pinned.is_dir() else local if (local/'.git').exists() else url
        subprocess.run(['git', 'init', '-q', dest], check=True)
        git = ['git', '-C', dest]
        subprocess.run([*git, 'fetch', '-q', '--update-shallow', '--depth=1', remote, revision], check=True)
        subprocess.run([*git, 'checkout', '-q', '--detach', revision], check=True)


def build_desktop():
    bun = build_bun()
    with tempfile.TemporaryDirectory() as temporary:
        stage = Path(temporary)
        root = stage/'DerpEcosystem'
        media = root/'vendor/derp-media-server'
        checkout_sources(stage, {'DerpEcosystem', 'DerpEcosystem/vendor/derp-media-server', 'DerpUI'})
        (root/'vendor/derp-ui').symlink_to(stage/'DerpUI', target_is_directory=True)
        subprocess.run([bun, 'install', '--frozen-lockfile', '--ignore-scripts'],
                       cwd=media, check=True, stdout=sys.stderr)
        (root/'node_modules').symlink_to(media/'node_modules', target_is_directory=True)
        subprocess.run(['git', 'apply', HERE/'desktop-resources.patch'], cwd=root, check=True)
        shutil.copyfile(HERE/'desktop-frame.ts', root/'panel/desktop-frame.ts')
        shutil.copyfile(HERE/'desktop-start.ts', root/'panel/desktop-start.ts')
        for name in ('group.html', 'index.html'):
            entry = root/'panel'/name
            source = entry.read_text()
            module = 'src="./panel.tsx"'
            if source.count(module) != 1:
                raise ValueError(f'DerpEcosystem entry module changed in {name}')
            entry.write_text(source.replace(module, 'src="./desktop-start.ts"'))
        # A retained AluminOS decoration follows its client through native merges.
        strip = root/'panel/group-strip.tsx'
        source = strip.read_text()
        identity = 'const id = Number(params.get("group"));'
        header = 'const header = state.header;'
        if source.count(identity) != 1 or source.count(header) != 1:
            raise ValueError('DerpEcosystem group identity contract changed')
        strip.write_text(source.replace(identity, identity.replace('const', 'let', 1))
                         .replace(header, header + '\n    if (header) id = header.group.id;'))
        # Native pointer routing delivers ordinary clicks directly to the Start button.
        panel = root/'panel/panel.tsx'
        click = 'if (e.detail === 0) void action(menuTrigger("launcher", e));'
        source = panel.read_text()
        if source.count(click) != 1:
            raise ValueError('DerpEcosystem launcher trigger changed')
        panel.write_text(source.replace(click, 'void action(menuTrigger("launcher", e));'))
        with (root/'panel/panel.tsx').open('a') as entry:
            entry.write('\nimport "./desktop-frame";\n')
        subprocess.run([bun, 'node_modules/vite/bin/vite.js', 'build', '-c', 'panel/vite.config.ts'],
                       cwd=root, check=True, stdout=sys.stderr)
        files = desktop_bundle(root/'dist/panel')
        files['res/ladybird/desktop/context-menu.html'] = (HERE/'context-menu.html').read_bytes()
        files['licenses/DerpUI.txt'] = (stage/'DerpUI/LICENSE').read_bytes()
        return files


def build_chrome(archive, expected, palette):
    # Use the same authenticated revision as the WebUI message handler.
    inputs = {'package.json', 'bun.lock', 'index.html', 'tsconfig.json', 'vite.config.ts'}
    with tempfile.TemporaryDirectory() as temporary:
        stage = Path(temporary)
        checkout_sources(stage, {'DerpUI'})
        root = stage/'DerpBird'
        root.mkdir()
        with tarfile.open(fileobj=io.BytesIO(checked(archive, expected))) as source:
            for member in source:
                parts = PurePosixPath(member.name).parts[1:]
                if not parts or (parts[0] not in {'src', 'patches'} and '/'.join(parts) not in inputs):
                    continue
                if member.isdir():
                    continue
                if '..' in parts or not member.isfile():
                    raise ValueError('Invalid DerpBird UI source: ' + member.name)
                path = root.joinpath(*parts)
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(source.extractfile(member).read())
        # The desktop project also declares a sibling checkout used only by its
        # DerpDesign demo harness. Omit it from both inputs to frozen install.
        manifest = root/'package.json'
        package = json.loads(manifest.read_text())
        del package['devDependencies']['@derpdesign/harness']
        manifest.write_text(json.dumps(package))
        lock = root/'bun.lock'
        lock.write_text(''.join(line for line in lock.read_text().splitlines(True)
                                if '"@derpdesign/harness":' not in line))
        bun = build_bun()
        subprocess.run([bun, 'install', '--frozen-lockfile', '--ignore-scripts'], cwd=root, check=True, stdout=sys.stderr)
        stylesheet = root/'vendor/ladybird/Base/res/ladybird/ladybird.css'
        stylesheet.parent.mkdir(parents=True)
        stylesheet.write_bytes(palette)
        dialog = root/'file-dialog'
        shutil.copytree(HERE/'file-dialog', dialog)
        (dialog/'chooser.html').rename(root/'chooser.html')
        entry = root/'src/main.tsx'
        startup = entry.read_text()
        bootstrap_error = "document.getElementById('app')!.textContent = `Unable to start browser UI: ${String(error)}`;"
        if startup.count('void start();') != 1 or startup.count(bootstrap_error) != 1:
            raise ValueError('Missing DerpBird startup entry')
        startup = startup.replace(bootstrap_error, 'reportStartupError(error);')
        entry.write_text(startup.replace('void start();', """function reportStartupError(error: unknown) {
  const detail = error instanceof Error ? error.message + ' ' + (error.stack ?? '') : String(error);
  const message = 'DerpBird startup failed: ' + detail;
  document.getElementById('app')!.textContent = message;
  document.title = message.slice(0, 256);
}
void start().catch(reportStartupError);"""))
        shell = root/'src/shell-main.tsx'
        with shell.open('a') as source:
            source.write("\nimport { observeFileDialog } from '../file-dialog/host';\n"
                         "import { observeQualification } from '../file-dialog/qualification';\n"
                         "import { observeFind } from '../file-dialog/find';\n"
                         "import { observeSiteSettings } from '../file-dialog/site-settings';\n"
                         "if (webui) { observeSiteSettings(webui); observeFind(webui); observeFileDialog(webui); observeQualification(webui); }\n")
        subprocess.run([bun, '--bun', 'run', 'build', '--config', 'file-dialog/vite.config.native.ts'],
                       cwd=root, check=True, stdout=sys.stderr)
        return chrome_bundle(root/'dist')


def write_bundle(files, output):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode='w', format=tarfile.USTAR_FORMAT) as archive:
        for name, data in sorted(files.items()):
            if name.startswith('/') or '..' in PurePosixPath(name).parts:
                raise ValueError('Invalid resource destination')
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = 0o644
            archive.addfile(info, io.BytesIO(data))
    data = stream.getvalue()
    if len(data) > LIMIT:
        raise ValueError('Resource tar exceeds kernel 32 MiB bound')
    output.mkdir(parents=True, exist_ok=False)
    (output/'resources.tar').write_bytes(data)
    manifest = dict(schema=1, sha256=digest(data), bytes=len(data), files=[
        dict(destination='/'+name, bytes=len(value), sha256=digest(value))
        for name, value in sorted(files.items())])
    (output/'resources.json').write_text(json.dumps(manifest, indent=2)+'\n')
    return manifest


def liberation_fonts(archive, expected):
    names={f'Liberation{family}-{style}.ttf'
           for family in ('Mono','Sans','Serif')
           for style in ('Regular','Bold','Italic','BoldItalic')}
    names.add('LICENSE')
    files={}
    with tarfile.open(fileobj=io.BytesIO(checked(archive,expected))) as source:
        for member in source:
            parts=PurePosixPath(member.name).parts
            if len(parts)!=2 or parts[1] not in names:
                continue
            name=parts[1]
            destination='licenses/Liberation.OFL.txt' if name=='LICENSE' else 'res/fonts/'+name
            if not member.isfile() or destination in files:
                raise ValueError('Invalid Liberation font resource')
            files[destination]=source.extractfile(member).read()
    if len(files)!=len(names):
        raise ValueError('Incomplete Liberation font archive')
    return files


def build(work, output):
    expected, filename, _ = (HERE/'source.lock').read_text().split()
    files = upstream(work/filename, expected)
    for line in (HERE/'dependencies.lock').read_text().splitlines():
        if line and not line.startswith('#'):
            expected, filename, _ = line.split()
            if filename == 'derpbird.tar.gz':
                files.update(derpbird_resources(work/filename, expected))
                files.update(build_chrome(work/filename, expected, files['res/ladybird/ladybird.css']))
                break
    else:
        raise ValueError('Missing DerpBird source pin')
    files.update(build_desktop())
    files['res/fonts.conf'] = (HERE/'fonts.conf').read_bytes()
    for line in (HERE/'data.lock').read_text().splitlines():
        expected, filename, _ = line.split()
        if filename == 'font-licenses/OFL.txt':
            files['licenses/NotoEmoji.OFL.txt'] = checked(work/filename, expected)
        elif filename == 'liberation-fonts.tar.gz':
            files.update(liberation_fonts(work/filename,expected))
    if 'licenses/NotoEmoji.OFL.txt' not in files:
        raise ValueError('Missing Noto Emoji license')
    return write_bundle(files, output)


def file_digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def resource_identity(work):
    local = [HERE/name for name in ('resources.py', 'source.lock', 'dependencies.lock',
             'desktop-sources.lock', 'data.lock', 'desktop-frame.ts', 'desktop-start.ts',
             'desktop-resources.patch', 'context-menu.html', 'fonts.conf')]
    local.extend(path for path in (HERE/'file-dialog').rglob('*') if path.is_file())
    inputs = {path.relative_to(HERE).as_posix(): file_digest(path) for path in local}
    # Authenticate the prepared archives even on a hit. Desktop checkouts and
    # their frozen frontend dependencies are pinned by desktop-sources.lock.
    for lock, names in [('source.lock', None), ('dependencies.lock', {'derpbird.tar.gz'}),
                        ('data.lock', {'font-licenses/OFL.txt', 'liberation-fonts.tar.gz'})]:
        for line in (HERE/lock).read_text().splitlines():
            if line and not line.startswith('#'):
                expected, filename, _ = line.split()
                if names is None or filename in names:
                    if file_digest(work/filename) != expected:
                        raise ValueError('Resource input digest mismatch: ' + str(work/filename))
    environment = {key: value for key, value in os.environ.items()
                   if key.startswith(('VITE_', 'BUN_', 'BROWSERSLIST_', 'NODE_', 'ESBUILD_'))
                   or key in ('SOURCE_DATE_EPOCH', 'TZ', 'LANG', 'LC_ALL', 'PATH')}
    tools = {'bun': file_digest(build_bun())}
    node = shutil.which('node')
    if node:
        tools['node'] = file_digest(Path(node))
    esbuild = os.environ.get('ESBUILD_BINARY_PATH')
    if esbuild and Path(esbuild).is_file():
        tools['esbuild'] = file_digest(Path(esbuild))
    return digest(json.dumps([inputs, tools, environment], sort_keys=True).encode())


def cached_build(work, output, cache):
    cache.mkdir(parents=True, exist_ok=True)
    names = ('resources.tar', 'resources.json')
    receipt = cache/'receipt.json'
    with (cache/'build.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        identity = resource_identity(work)
        try:
            previous = json.loads(receipt.read_bytes())
        except (FileNotFoundError, ValueError):
            previous = None
        recorded = previous.get('outputs') if isinstance(previous, dict) else None
        if not (isinstance(recorded, dict) and previous.get('identity') == identity
                and all((cache/name).is_file() and file_digest(cache/name) == recorded.get(name)
                        for name in names)):
            with tempfile.TemporaryDirectory(dir=cache) as temporary:
                stage = Path(temporary)/'bundle'
                build(work, stage)
                outputs = {name: file_digest(stage/name) for name in names}
                (stage/'receipt.json').write_text(json.dumps(dict(identity=identity, outputs=outputs)))
                for name in (*names, 'receipt.json'):
                    (stage/name).replace(cache/name)
        output.mkdir(parents=True, exist_ok=False)
        for name in names:
            shutil.copyfile(cache/name, output/name)
        return json.loads((output/'resources.json').read_bytes())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(build(args.work, args.output)))
