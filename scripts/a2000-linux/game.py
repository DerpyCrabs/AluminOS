"""Stage Wine and the installed graphics runtime, never the game or a host prefix."""
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess


HERE = Path(__file__).resolve().parent
PARTITION = Path('/dev/nvme0n1p4')
GAME = Path('/native/games/Cyberpunk 2077')
PROFILE = Path('/home/browser/win64/AppData/Local/CD Projekt Red/Cyberpunk 2077/UserSettings.json')
DLL_DIR = Path('/native/win64/dlls')
# The x64 DXVK 3.2, vkd3d-proton 3.1 and Visual C++ binaries installed on
# the AluminOS volume. Do not silently substitute Wine's D3D implementations.
DLLS = {
    'dxgi.dll': 'c9d8198e15ce6415901868fc1a6ba301ffd2ceea328d2367686253895ef9836c',
    'd3d11.dll': '9e521b5bf5d65f1873b3163bca8002cf0c9c50ab44477e9627c5dcb6a36ab2ba',
    'd3d12.dll': '502694a5fd5e06381ef2cdb33359c5948b6a012938902ddc9e9b381841bc0ce7',
    'd3d12core.dll': '0dfd690a39ef8361ca3b64e9fd8e945b27d2c568dac5dc0dce1a45abf65914cc',
    'vcruntime140.dll': '67c59287d95c6deb33e1c2093211769dd13ad6cbe3b86beb7d07a26fd9846e2c',
    'vcruntime140_1.dll': 'af13f1f10d71b8ed1f6ffe050fd545fcdd188aff62bdac6f992e50710feaeece',
    'msvcp140.dll': 'ea263a76ae53c50075fd9a60e2717d2be5cec3f6a4c127ed75bb75ebe884ac24',
}


def read_volume(path: Path) -> bytes:
    if path != PROFILE and not (path.parent == DLL_DIR and path.name in DLLS):
        raise ValueError(f'Unexpected AluminOS runtime input {path}')
    # No -w, no mount and no debugfs output file. debugfs returns success on
    # some lookup failures, so also check the bytes before installing them.
    data = subprocess.check_output(
        ['sudo', '-n', 'debugfs', '-R', f'cat "{path}"', PARTITION],
        stderr=subprocess.PIPE)
    if not data:
        raise RuntimeError(f'Missing {path} on {PARTITION}')
    return data


def graphics_profile(data: bytes, *, dlss: bool = False) -> dict:
    settings = json.loads(data)
    groups = [g for g in settings['data']
              if g['group_name'].startswith(('/graphics/', '/video/'))]
    values = {o['name']: o['value'] for g in groups for o in g['options']}
    if (values.get('Resolution') != '1280x720' or values.get('WindowMode') != 'Windowed'
            or values.get('ResolutionScaling') != 'FSR2' or values.get('FSR2') != 'Auto'
            or values.get('RayTracing') is not False or values.get('RayTracedPathTracing') is not False):
        raise ValueError('Expected the AluminOS 720p windowed FSR2 Auto / RT off profile')
    # Reduce demand for local memory on the A2000 when streaming
    # the street. Both reference drivers and Nova use this same guest copy.
    for group in groups:
        for option in group['options']:
            if option['name'] in ('TextureQuality', 'CrowdDensity'):
                option.update(value='Low', index=option['values'].index('Low'))
            elif dlss and option['name'] == 'ResolutionScaling':
                option.update(value='DLSS', index=0)
    # Keep character creation suitable for capture in the temporary Wine
    # profile. Only these two documented gameplay options enter the guest.
    groups.append({'group_name': '/gameplay/misc', 'options': [
        {'name': 'CensorNudity', 'type': 'bool', 'value': True, 'default_value': False},
        {'name': 'EnableTelemetry', 'type': 'bool', 'value': False, 'default_value': False},
    ]})
    return {'version': settings['version'], 'data': groups}


def install_runtime(dest: Path, read=read_volume, *, dlss: bool = False):
    profile = graphics_profile(read(PROFILE), dlss=dlss)
    dest.mkdir(parents=True, exist_ok=True)
    (dest / 'UserSettings.json').write_text(json.dumps(profile))
    for name, sha256 in DLLS.items():
        data = read(DLL_DIR / name)
        if hashlib.sha256(data).hexdigest() != sha256:
            raise RuntimeError(f'Unexpected AluminOS runtime binary {name}')
        (dest / name).write_bytes(data)
    if dlss:
        import nvidia
        nvidia.dlss_wine_dlls(dest)


def wine_files():
    """Resolve the ELF dependencies as data, without executing the Wine loader."""
    lib = Path('/usr/lib')
    unix = lib / 'wine/x86_64-unix'
    plugins = ('crypt32 dnsapi dwrite mountmgr msv1_0 netapi32 nsiproxy ntdll '
               'opengl32 secur32 win32u winealsa winebus wined3d winevulkan '
               'winewayland ws2_32').split()
    # These are dlopen dependencies. Wine's PE loader also uses fonts, NLS,
    # and both sets of PE files to initialize a fresh WoW64 prefix.
    dynamic = ('libdbus-1.so.3 libEGL.so.1 libfontconfig.so.1 libfreetype.so.6 '
               'libgnutls.so.30 libSDL2-2.0.so.0 libvulkan.so.1 libwayland-cursor.so.0').split()
    pending = [Path('/usr/bin/wine'), Path('/usr/bin/wineserver'), unix / 'wine',
               unix / 'wine-preloader', lib / 'ld-linux-x86-64.so.2']
    pending += [unix / (p + '.so') for p in plugins] + [lib / name for name in dynamic]
    seen = set()
    while pending:
        src = pending.pop()
        if src in seen:
            continue
        if not src.is_file() or not src.resolve().is_relative_to('/usr'):
            raise RuntimeError(f'Missing or unexpected Wine dependency {src}')
        seen.add(src)
        table = subprocess.check_output(['readelf', '-Wd', src], text=True,
                                        env={'PATH': '/usr/bin', 'LC_ALL': 'C'})
        for name in re.findall(r'\(NEEDED\).*?\[([^\]]+)\]', table):
            if '/' in name:
                raise RuntimeError(f'Unexpected DT_NEEDED of {src}: {name}')
            pending.append((unix if (unix / name).is_file() else lib) / name)
    return seen


def install_wine(root: Path):
    for src in sorted(wine_files()):
        dst = root / src.relative_to('/')
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(src, dst)
    for folder in ('lib/wine/x86_64-windows', 'lib/wine/i386-windows', 'lib/gconv',
                   'share/wine/nls', 'share/wine/fonts', 'share/wine/winmd'):
        shutil.copytree(Path('/usr') / folder, root / 'usr' / folder,
                        ignore=shutil.ignore_patterns('*.a'))
    shutil.copyfile('/usr/share/wine/wine.inf', root / 'usr/share/wine/wine.inf')
    for file in ('wineboot.exe', 'winevulkan.dll', 'winewayland.drv', 'reg.exe'):
        if not (root / 'usr/lib/wine/x86_64-windows' / file).is_file():
            raise RuntimeError(f'Missing Wine module {file}')


def install(root: Path, *, dlss: bool = False):
    """Called by image.py only for a guest that will receive the game share."""
    if root.resolve() == Path('/'):
        raise ValueError('Refusing to install into the host root')
    install_runtime(root / 'a2000/win64', dlss=dlss)
    install_wine(root)
    (root / 'game').mkdir(exist_ok=True)
    (root / 'a2000/alsa.conf').write_text('pcm.default { type null }\n')
    shutil.copyfile(HERE / 'game.sh', root / 'a2000/game.sh')
    (root / 'a2000/game.sh').chmod(0o755)


if __name__ == '__main__':
    # These checks only exercise the packager, even on a machine with Wine.
    import tempfile
    import unittest

    class PackagerTests(unittest.TestCase):
        def profile(self, tracing=False):
            options = dict(Resolution='1280x720', WindowMode='Windowed',
                           ResolutionScaling='FSR2', FSR2='Auto',
                           RayTracing=tracing, RayTracedPathTracing=False)
            return json.dumps({'version': 140, 'data': [
                {'group_name': '/controls/vehicle', 'options': []},
                {'group_name': '/graphics/presets', 'options': [
                    {'name': name, 'value': value} for name, value in options.items()]},
            ]}).encode()

        def test_filter_profile(self):
            config = graphics_profile(self.profile())
            self.assertEqual([g['group_name'] for g in config['data']],
                             ['/graphics/presets', '/gameplay/misc'])
            dlss = graphics_profile(self.profile(), dlss=True)
            scaling, = [o for o in dlss['data'][0]['options'] if o['name'] == 'ResolutionScaling']
            self.assertEqual(scaling['value'], 'DLSS')
            with self.assertRaises(ValueError):
                graphics_profile(self.profile(tracing=True))

        def test_guest_memory_budget(self):
            source = json.loads(self.profile())
            for name in ('TextureQuality', 'CrowdDensity'):
                source['data'][1]['options'].append(dict(name=name, value='High', index=2,
                                                         values=['Low', 'Medium', 'High']))
            config = graphics_profile(json.dumps(source).encode())
            self.assertEqual([(o['value'], o['index']) for o in config['data'][0]['options'][-2:]],
                             [('Low', 0), ('Low', 0)])

        def test_guest_character_creation_settings(self):
            source = json.loads(self.profile())
            source['data'].append({'group_name': '/gameplay/misc', 'options': [
                {'name': 'CensorNudity', 'value': False},
                {'name': 'EnableTelemetry', 'value': True},
                {'name': 'Unrelated', 'value': True},
            ]})
            config = graphics_profile(json.dumps(source).encode())
            misc, = [g for g in config['data'] if g['group_name'] == '/gameplay/misc']
            self.assertEqual([item['name'] for item in misc['options']],
                             ['CensorNudity', 'EnableTelemetry'])
            self.assertIs(misc['options'][0]['value'], True)
            self.assertIs(misc['options'][1]['value'], False)
            for item in misc['options']:
                self.assertEqual(item['type'], 'bool')
                self.assertIs(item['default_value'], False)

        def test_no_game_files_or_unverified_dlls(self):
            with self.assertRaises(ValueError):
                read_volume(GAME / 'bin/x64/Cyberpunk2077.exe')
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                with self.assertRaisesRegex(RuntimeError, 'dxgi.dll'):
                    install_runtime(root, lambda path: self.profile() if path == PROFILE else b'MZ')
                self.assertFalse(list(root.glob('*.dll')))

        def test_no_host_install(self):
            with self.assertRaises(ValueError):
                install(Path('/'))

    unittest.main()
