import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class NativeUsbAudioOwner(unittest.TestCase):
    def test_diagnostic_record_uses_one_console_write(self):
        root=Path(__file__).resolve().parents[2]
        parent=root/'target/native-usb-audio-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            executable=Path(directory)/'diagnostic'
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror',
                '-I'+str(root/'toolchains/cxx/current/services'),
                str(Path(__file__).with_name('fixtures')/'native_diagnostic.cpp'),
                '-Wl,--wrap=write','-o',str(executable)],check=True)
            subprocess.run([str(executable)],check=True,timeout=10)

    def test_pinned_condition_worker_stop_protocol(self):
        root=Path(__file__).resolve().parents[2]
        subprocess.run(['python3','-B',str(root/'toolchains/cxx/current/test_mlibc_condition.py'),
            '--source',str(root/'target/current-sdk/native-source/mlibc/options/internal/generic/threads.cpp'),
            '--output',str(root/'target/native-usb-audio-tests/condition')],check=True)

    def test_drain_retires_device_fifo_before_stop(self):
        root=Path(__file__).resolve().parents[2]
        parent=root/'target/native-usb-audio-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            executable=Path(directory)/'drain'
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-I'+str(root/'toolchains/cxx/current/services'),str(Path(__file__).with_name('fixtures')/'native_audio_drain.cpp'),'-o',str(executable)],check=True)
            subprocess.run([str(executable)],check=True,timeout=10)

    def test_application_admission_pcm_and_retirement(self):
        root=Path(__file__).resolve().parents[2]
        parent=root/'target/native-usb-audio-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out=Path(directory)
            source=Path(__file__).with_name('fixtures')/'native_usb_audio.rs'
            (out/'test.rs').write_text(source.read_text().replace('@ROOT@',str(root)))
            subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2024','--test',str(out/'test.rs'),'-o',str(out/'test')],check=True)
            subprocess.run([str(out/'test')],check=True,timeout=10)


if __name__=='__main__':unittest.main()
