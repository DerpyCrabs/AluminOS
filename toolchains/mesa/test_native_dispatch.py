from pathlib import Path
import subprocess
import tempfile
import re
import unittest

class NativeGpuDispatch(unittest.TestCase):
    def test_device_home_parallel_clients_inline_calls_and_teardown(self):
        root=Path(__file__).resolve().parents[2];mesa=root/'toolchains/mesa'
        parent=root/'target/native-dispatch-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out=Path(directory);(out/'c11').mkdir()
            (out/'c11/threads.h').write_text('#include <threads.h>\nint mock_create(thrd_t*,thrd_start_t,void*);\n#define thrd_create mock_create\n')
            subprocess.run(['cc','-std=c11','-pthread','-Wall','-Wextra','-Werror','-Dclock_gettime=mock_profile_clock','-I'+str(out),'-I'+str(mesa),
                str(mesa/'nvk_native_dispatch.c'),str(mesa/'fixtures/native_dispatch.c'),'-o',str(out/'test')],check=True)
            subprocess.run([str(out/'test')],check=True,timeout=15)
            prof=subprocess.run([str(out/'test'),'profile'],check=True,timeout=15,capture_output=True,text=True)
            rows=re.findall(r'^dispatch-profile-call (\d+) generic (samehome|crosshome) (\d+) (\d+) (\d+) (\d+) (-?\d+)$',prof.stderr,re.M)
            self.assertEqual(len(rows),1204)
            self.assertEqual({r[1] for r in rows},{'samehome','crosshome'})
            for i,row in enumerate(rows):
                self.assertEqual(int(row[0]),i)
                stamps=list(map(int,row[2:6]));self.assertEqual(stamps,sorted(stamps))
                self.assertGreater(stamps[0],0)
            self.assertIn('reserved=1204 complete=1204 overflow=0 incomplete=0',prof.stderr)

if __name__=='__main__':unittest.main()
