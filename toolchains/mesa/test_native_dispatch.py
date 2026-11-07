from pathlib import Path
import subprocess
import tempfile
import unittest

class NativeGpuDispatch(unittest.TestCase):
    def test_device_home_parallel_clients_inline_calls_and_teardown(self):
        root=Path(__file__).resolve().parents[2];mesa=root/'toolchains/mesa'
        parent=root/'target/native-dispatch-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out=Path(directory);(out/'c11').mkdir()
            (out/'c11/threads.h').write_text('#include <threads.h>\nint mock_create(thrd_t*,thrd_start_t,void*);\n#define thrd_create mock_create\n')
            subprocess.run(['cc','-std=c11','-pthread','-Wall','-Wextra','-Werror','-I'+str(out),'-I'+str(mesa),
                str(mesa/'nvk_native_dispatch.c'),str(mesa/'fixtures/native_dispatch.c'),'-o',str(out/'test')],check=True)
            subprocess.run([str(out/'test')],check=True,timeout=15)

if __name__=='__main__':unittest.main()
