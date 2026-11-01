"""Execute the SDK export-validation loop and bound its AST visits."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/'personality/browser-shell'))
import module_validation

class ModuleValidation(unittest.TestCase):
    @unittest.skipUnless(os.environ.get('ALUMINOS_LIBJS_SOURCE'), 'explicit pinned LibJS source required')
    def test_export_names_and_linear_ast_visits(self):
        source = Path(os.environ['ALUMINOS_LIBJS_SOURCE'])/'Parser.cpp'
        self.assertEqual(module_validation.sha(source), module_validation.SOURCE)
        original = source.read_text()
        patched = module_validation.patch(original)
        parent = ROOT/'target/module-validation-tests'
        parent.mkdir(parents=True, exist_ok=True)
        output = Path(tempfile.mkdtemp(dir=parent))
        for name, text, linear, success in [('original',original,False,True), ('indexed',patched,True,True), ('quadratic-mutant',original,True,False)]:
            block = text[text.index('void Parser::parse_module('):]
            block = block[:block.index('\nNonnullRefPtr<Declaration const> Parser::parse_declaration()')]
            start = block.index('    HashTable<Utf16FlyString> declared_names;') if linear and name=='indexed' else block.index('    for (auto& export_statement : program.exports())')
            body = block[start:block.rfind('}')]
            run = output/name; run.mkdir()
            (run/'validation.inc').write_text(body)
            (run/'driver.cpp').write_bytes((ROOT/'tests/desktop-ux/fixtures/module-validation/driver.cpp').read_bytes())
            command = [os.environ.get('CXX','c++'),'-std=c++20','-O2',str(run/'driver.cpp'),'-o',str(run/'test')]
            if linear: command.insert(1,'-DREQUIRE_LINEAR')
            with (run/'build.log').open('w') as log:
                subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
            with (run/'run.log').open('w') as log:
                result = subprocess.run([str(run/'test')],cwd=run,stdout=log,stderr=subprocess.STDOUT)
            self.assertEqual(result.returncode==0,success,name)
        print('Module validation artifacts:',output)

if __name__ == '__main__': unittest.main()
