"""Execute production readiness admission with both host/child orderings."""
from pathlib import Path
import os
import resource
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
class RuntimeMount(unittest.TestCase):
    def test_pending_child_does_not_access_uncommitted_host(self):
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        text=(ROOT/'personality/derp-desktop/GuestEntry.cpp').read_text()
        begin=text.index('JS::ThrowCompletionOr<void> mount_surface(')
        end=text.index('    auto bridge = TRY(runtime_bridge(runtime_id, vm));',begin)
        prefix=text[begin:end]
        body=prefix+'    (void)vm; ++mounted; return {};\n}\n'
        broken=body.replace(' && runtime->value.ready','')
        self.assertNotEqual(body,broken)
        parent=ROOT/'target/runtime-mount-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        fixture=Path(__file__).parent/'fixtures/runtime-mount/main.cpp'
        for name,source,passes in [('production',body,True),('unready-host',broken,False)]:
            out=output/name;out.mkdir();(out/'mount.inc').write_text(source)
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror','-I'+str(out),str(fixture),'-o',str(out/'test')],check=True)
            result=subprocess.run([str(out/'test')],capture_output=True)
            (out/'result.txt').write_bytes(result.stdout+result.stderr)
            self.assertEqual(result.returncode==0,passes)
        print('Runtime admission evidence:',output)
if __name__=='__main__':unittest.main()
