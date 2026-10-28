#!/usr/bin/env python3
"""ISA command checks, including actual baseline PCH/forwarding syntax."""
import importlib.util,json,pathlib,shlex,socket,unittest
assert socket.gethostname().startswith('spark')
root=pathlib.Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('audit',root/'toolchains/cxx/arm-browser/derivative15/recipe/audit-closure.py');audit=importlib.util.module_from_spec(spec);spec.loader.exec_module(audit)
class AuditTest(unittest.TestCase):
 def test_recorded_baseline_commands_and_feature_substitution(self):
  count=0
  for db in pathlib.Path('/home/crab/Projects/AluminOS-closure15-normal01/work/build').glob('aarch64-*/compile_commands.json'):
   for row in json.loads(db.read_text()):
    if pathlib.Path(row['file']).suffix not in ('.c','.cc','.cpp','.cxx','.C','.c++'):continue
    args=row.get('arguments') or shlex.split(row['command'])
    self.assertEqual(audit.compile_issues(args,'armv8-a','1'),[],row['file'])
    args=['-march=armv8-a+lse' if a=='-march=armv8-a' else a for a in args]
    self.assertEqual(audit.compile_issues(args,'armv8-a+lse','1'),[],row['file']);count+=1
  self.assertGreater(count,4000);print('recorded C/C++ commands verified:',count)
 def test_later_override_does_not_hide_behind_required_flag(self):
  args=['clang','--target=aarch64-unknown-aluminos','-march=armv8-a+lse','-mtp=el1','-mno-outline-atomics','-ftls-model=local-exec','-mno-strict-align']
  for bad in [['-march=armv8-a'],['-mcpu=native'],['-Xclang','-target-feature','-Xclang','-lse'],['@opaque.rsp'],['--target=aarch64-linux-gnu'],['-mtp=el0']]:
   with self.subTest(bad=bad):self.assertTrue(audit.compile_issues(args+bad,'armv8-a+lse','1'))
if __name__=='__main__':unittest.main()
