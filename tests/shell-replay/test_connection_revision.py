"""Actual native metadata function must publish network-only state changes."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]


def function(source, signature):
    start=source.index(signature);brace=source.index('{',start);depth=1;end=brace+1
    while depth:
        depth+=(source[end]=='{')-(source[end]=='}');end+=1
    return source[start:end]+'\n'


class ConnectionRevision(unittest.TestCase):
    def test_actual_metadata_revision_changes_without_window_mutation(self):
        body=function((ROOT/'personality/browser-shell/NativeBridge.cpp').read_text(),'void refresh_metadata(')
        line='    signature.appendff("network:{}:{}:{};", aluminos_shell_network_lease_v1(), aluminos_shell_wifi_link_v1(), aluminos_shell_wifi_count_v1());\n'
        self.assertEqual(body.count(line),1)
        output=ROOT/'target/connection-revision';output.mkdir(parents=True,exist_ok=True)
        run=Path(tempfile.mkdtemp(prefix='run-',dir=output))
        for name,source in [('original',body.replace(line,'')),('fixed',body)]:
            directory=run/name;directory.mkdir();(directory/'connection-revision.inc').write_text(source)
            executable=directory/'revision'
            with (directory/'compile.log').open('wb') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O0','-Wall','-Wextra','-Werror','-I'+str(directory),
                                str(ROOT/'tests/shell-replay/fixtures/connection-revision.cpp'),'-o',str(executable)],
                               stdout=log,stderr=subprocess.STDOUT,check=True)
            with (directory/'result.log').open('wb') as log:
                result=subprocess.run([str(executable)],stdout=log,stderr=subprocess.STDOUT)
            if name=='fixed':self.assertEqual(result.returncode,0)
            else:self.assertNotEqual(result.returncode,0,'old native signature misses network-only changes')
        print('Retained exact function/compiler/red-green:',run)


if __name__=='__main__':unittest.main()
