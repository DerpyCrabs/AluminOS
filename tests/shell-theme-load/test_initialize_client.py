"""Execute the extracted production theme failure path on mind only."""
import hashlib
import json
import os
from pathlib import Path
import resource
import shutil
import socket
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[2]
HERE=Path(__file__).resolve().parent
LOGGER='b9a465666ae48b391af4993d9e5014be19989cb7e1c6996220a4f44c65efcb1a'
BLOCK='''    if (theme.is_error()) {
        AluminOSShell::Diagnostics::theme_load_failure(id,width,height,last_view,theme.error());
        return 5;
    }'''
CACHE='    Web::Fetch::Fetching::set_http_memory_cache_enabled(true);\n'
TRACE='    AluminOSShell::Trace::record(AluminOSShell::Trace::ViewCreate,id);\n'

def function(source):
    anchor='u32 initialize_client('
    if source.count(anchor)!=1:raise ValueError('unique production initialize_client required')
    start=source.index(anchor);body=source.index('{',start);depth=1;end=body+1
    while depth:
        if source[end]=='{':depth+=1
        if source[end]=='}':depth-=1
        end+=1
    return source[start:end]+'\n'


class ThemeFailure(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if socket.gethostname()!='lunarempire':raise RuntimeError('x86 executable controls require mind')
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        output=ROOT/'artifacts/platform/theme-load';output.mkdir(parents=True,exist_ok=True)
        cls.output=Path(tempfile.mkdtemp(prefix='production-',dir=output));print('Retained theme failure controls:',cls.output)
        cls.compiler=shutil.which(os.environ.get('CXX','c++'))
        (cls.output/'compiler.txt').write_text(subprocess.check_output([cls.compiler,'--version'],text=True))
        cls.actual=function((ROOT/'personality/browser-shell/Embedding.cpp').read_text())
        cls.original=(HERE/'fixtures/original-initialize-client.inc').read_text()
        cls.helper=(ROOT/'personality/browser-shell/ThemeLoadDiagnostic.h').read_text()
        cls.logger=ROOT/'toolchains/cxx/libc-memory-latency/retention-log.h'
        assert hashlib.sha256(cls.logger.read_bytes()).hexdigest()==LOGGER
        files=[ROOT/'personality/browser-shell/Embedding.cpp',ROOT/'personality/browser-shell/ThemeLoadDiagnostic.h',cls.logger,ROOT/'personality/libc/include/aluminos/runtime-v1.h',HERE/'fixtures/initialize-client.cpp',HERE/'fixtures/original-initialize-client.inc',Path(cls.compiler).resolve()]
        (cls.output/'inputs.json').write_text(json.dumps({str(path):hashlib.sha256(path.read_bytes()).hexdigest() for path in files},indent=2)+'\n')

    def compile(self,name,source,helper=None):
        out=self.output/name;out.mkdir()
        header=out/'source/personality/browser-shell/ThemeLoadDiagnostic.h';header.parent.mkdir(parents=True)
        header.write_text(self.helper if helper is None else helper)
        logger=out/'source/toolchains/cxx/libc-memory-latency/retention-log.h';logger.parent.mkdir(parents=True);shutil.copyfile(self.logger,logger)
        shutil.copyfile(HERE/'fixtures/initialize-client.cpp',out/'fixture.cpp');(out/'initialize-client.inc').write_text(source)
        binary=out/'test';argv=[self.compiler,'-std=c++23','-O0','-g0','-Wall','-Wextra','-Werror','-fno-builtin-malloc','-idirafter',str(ROOT/'personality/libc/include'),str(out/'fixture.cpp'),'-o',str(binary)]
        argv.append('-DEXPECT_TRACE='+str(int(TRACE in source)))
        argv.append('-DEXPECT_CACHE='+str(int(CACHE in source)))
        argv.append('-DEXPECT_ROLE='+str(int('bool displayed=true' in source)))
        argv += ['-Wl,--wrap='+name for name in ('malloc','calloc','realloc','free')]
        (out/'command.txt').write_text(repr(argv)+'\n')
        with (out/'build.log').open('wb') as log:subprocess.run(argv,stdout=log,stderr=subprocess.STDOUT,check=True)
        return binary

    def run_case(self,binary,case):
        with (binary.parent/(case+'.log')).open('wb') as log:return subprocess.run([str(binary),case],stdout=log,stderr=subprocess.STDOUT).returncode

    def test_production_lifecycle_retains_failure_reporting_and_observation(self):
        self.assertEqual(self.actual.count(BLOCK),1)
        self.assertEqual(self.actual.count(TRACE),1)
        self.assertEqual(self.actual.replace(TRACE,'').replace(CACHE,'').replace(BLOCK,'    if (theme.is_error()) return 5;').replace(',bool displayed=true','').replace(',profile,displayed)',',profile)'),self.original)

    def test_failure_categories_and_lifecycle_without_allocation(self):
        binary=self.compile('fixed',self.actual)
        for case in ('errno','syscall','literal','negative','success','exception','invalid','dimensions','service'):
            self.assertEqual(self.run_case(binary,case),0,case)

    def test_original_failure_lacks_diagnostic_but_success_is_unchanged(self):
        binary=self.compile('original',self.original)
        self.assertNotEqual(self.run_case(binary,'errno'),0)
        for case in ('success','exception','invalid','dimensions'):self.assertEqual(self.run_case(binary,case),0,case)

    def test_diagnostic_heap_allocation_mutation_is_rejected(self):
        helper=self.helper.replace('    AluminosRetention12::Log log(', '    void* volatile forbidden = malloc(1); free(forbidden);\n    AluminosRetention12::Log log(')
        self.assertNotEqual(helper,self.helper)
        binary=self.compile('allocation-negative',self.actual,helper)
        self.assertEqual(self.run_case(binary,'errno'),88)

if __name__=='__main__':unittest.main()
