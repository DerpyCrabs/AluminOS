"""Execute extracted production native open/Promise callbacks without a guest."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[3]
class NativeOpen(unittest.TestCase):
    def test_actual_output_allocation_uses_required_size(self):
        source=(ROOT/'personality/derp-desktop/RustHost.cpp').read_text()
        start=source.index('static ErrorOr<ByteBuffer> output_bytes(')
        end=source.index('static ErrorOr<AluminOSDerp::Target> ready(',start)
        (ROOT/'target').mkdir(exist_ok=True)
        directory=Path(tempfile.mkdtemp(dir=ROOT/'target',prefix='native-output-binding-'))
        (directory/'native-output.inc').write_text(source[start:end])
        binary=directory/'test'
        with (directory/'compile.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O0','-Wall','-Wextra','-Werror',
                '-I',str(directory),str(Path(__file__).with_name('fixtures')/'native-output.cpp'),'-o',str(binary)],check=True,stdout=log,stderr=subprocess.STDOUT)
        with (directory/'result.log').open('w') as log:subprocess.run([str(binary)],check=True,stdout=log,stderr=subprocess.STDOUT)
        self.assertIn('PASS actual native output',(directory/'result.log').read_text())

    def test_actual_binding_resolves_path_before_typed_launch(self):
        source=Path(os.environ.get('ALUMINOS_OPEN_BINDINGS_SOURCE',ROOT/'personality/derp-desktop/Bindings.cpp')).read_text()
        start=source.index('static Optional<Web::HTML::CrossProcessId> source_document(')
        end=source.index('static JS::ThrowCompletionOr<JS::Value> root(',start)
        (ROOT/'target').mkdir(exist_ok=True)
        directory=Path(tempfile.mkdtemp(dir=ROOT/'target',prefix='native-open-binding-'))
        helper=(ROOT/'personality/derp-desktop/ScriptValues.h').read_text()
        identity=helper[helper.index('inline Optional<Web::HTML::CrossProcessId> source_document('):].split('\n}',1)[0]+'\n}\n'
        (directory/'native-open.inc').write_text(identity+source[start:end])
        binary=directory/'test'
        with (directory/'compile.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O0','-Wall','-Wextra','-Werror',
                '-Wno-misleading-indentation','-I',str(directory),str(Path(__file__).with_name('fixtures')/'native-open.cpp'),'-o',str(binary)],check=True,stdout=log,stderr=subprocess.STDOUT)
        with (directory/'result.log').open('w') as log:subprocess.run([str(binary)],check=True,stdout=log,stderr=subprocess.STDOUT)
        self.assertIn('PASS actual native path resolver',(directory/'result.log').read_text())
if __name__=='__main__':unittest.main()
