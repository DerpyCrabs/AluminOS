import os
from pathlib import Path
import subprocess
import tempfile
import unittest


def _build_audio_mixer(root: Path, out: Path) -> None:
    derp = os.environ.get('ALUMINOS_DERPL_BIN', str(Path.home() / 'Projects/DerpL/bin/derp'))
    pkg = root / 'drivers/audio/derpl/audio_mixer'
    for args, output in [
        (['build', '.', '--lib', '--release'], 'libaudio_mixer.a'),
        (['emit-rust-ffi', '.', '--module', '--freestanding', '--no-alloc'], 'audio_mixer_ffi.rs'),
    ]:
        subprocess.run([derp, *args, '--target-dir', str(out / 'derpl'), '-o', str(out / output)],
                       cwd=pkg, check=True)
    text = (root / 'kernel/src/derpl_bridge.rs').read_text()
    body = text.split('pub(crate) mod audio_mixer {', 1)[1].split('\n}', 1)[0]
    body = body.split('\n    #[test]\n', 1)[0]
    (out / 'derpl_bridge.rs').write_text(f'#[allow(dead_code)]\npub(crate) mod audio_mixer {{{body}\n}}\n')


class NativeUsbAudioOwner(unittest.TestCase):
    def test_pinned_condition_worker_stop_protocol(self):
        root=Path(__file__).resolve().parents[2]
        subprocess.run(['python3','-B',str(root/'toolchains/cxx/current/test_mlibc_condition.py'),
            '--source',str(root/'target/current-sdk/native-source/mlibc/options/internal/generic/threads.cpp'),
            '--output',str(root/'target/native-usb-audio-tests/condition')],check=True)

    def test_application_admission_pcm_and_retirement(self):
        root=Path(__file__).resolve().parents[2]
        parent=root/'target/native-usb-audio-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out=Path(directory)
            _build_audio_mixer(root, out)
            source=Path(__file__).with_name('fixtures')/'native_usb_audio.rs'
            (out/'test.rs').write_text(source.read_text().replace('@ROOT@',str(root)))
            env = {**os.environ, 'OUT_DIR': str(out)}
            subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2024','--test',str(out/'test.rs'),
                '-L',f'native={out}','-l','static=audio_mixer','-o',str(out/'test')],env=env,check=True)
            subprocess.run([str(out/'test'),'--test-threads=1'],check=True,timeout=10)


if __name__=='__main__':unittest.main()
