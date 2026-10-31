"""Execute actual frontend lifecycle/pointer code against the real Rust service."""
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
sys.dont_write_bytecode=True
ROOT=Path(__file__).resolve().parents[2]
FIXTURES=Path(__file__).with_name('fixtures')

def method(source,signature):
    start=source.index(signature)
    body=re.search(r'\n\s*\{',source[start:])
    brace=start+body.end()-1;depth=1;end=brace+1
    while depth:
        depth+=(source[end]=='{')-(source[end]=='}');end+=1
    return source[start:end]

class Activation(unittest.TestCase):
    def test_actual_activation_reacquires_only_through_public_focus(self):
        output=ROOT/'target';output.mkdir(exist_ok=True)
        directory=Path(tempfile.mkdtemp(dir=output,prefix='interaction-activation-'))
        header=Path(os.environ.get('ALUMINOS_INTERACTION_SOURCE',ROOT/'personality/browser-shell/Interaction.h'))
        source=header.read_text()
        signatures=['uint32_t set_window_focus(bool active)','uint32_t run(Operation op,',
                    'GC::Ptr<Web::DOM::Node> focused_control() const','uint32_t synchronize(bool blur']
        enum_start=source.index('enum Operation {');enum_end=source.index(';',enum_start)+1
        methods=source[enum_start:enum_end]+'\n'+'\n'.join(method(source,s) for s in signatures)
        (directory/'interaction-methods.inc').write_text(methods+'\n')
        source=(ROOT/'personality/browser-shell/Embedding.cpp').read_text()
        (directory/'pointer-method.inc').write_text(method(source,'extern "C" uint32_t aluminos_shell_v1_pointer(')+'\n')
        manifest='[package]\nname="interaction-activation-service"\nversion="0.1.0"\nedition="2024"\n[workspace]\n[lib]\ncrate-type=["staticlib"]\npath='+repr(str(FIXTURES/'interaction-service.rs')).replace("'",'"')+'\n[dependencies]\naluminos-browser-interaction={path="'+str(ROOT/'personality/browser-interaction')+'"}\naluminos-interaction={path="'+str(ROOT/'services/interaction')+'"}\n'
        (directory/'Cargo.toml').write_text(manifest)
        def run(command,name):
            with (directory/name).open('w') as log:
                subprocess.run(command,check=True,stdout=log,stderr=subprocess.STDOUT)
        run(['cargo','+nightly-2026-10-26','build','--manifest-path',str(directory/'Cargo.toml'),
             '--target-dir',str(output/'interaction-activation-service'),'-j2'],'rust.log')
        binary=directory/'test'
        run([os.environ.get('CXX','c++'),'-std=c++20','-O0','-Wall','-Wextra','-Werror',
             '-Wno-missing-field-initializers','-I',str(directory),
             '-I',str(ROOT/'personality/libc/browser/include'),
             str(FIXTURES/'interaction-activation.cpp'),
             str(output/'interaction-activation-service/debug/libinteraction_activation_service.a'),
             '-ldl','-lpthread','-lm','-o',str(binary)],'cxx.log')
        run([str(binary)],'result.log')
        self.assertIn('PASS actual interaction activation',(directory/'result.log').read_text())

if __name__=='__main__':unittest.main()
