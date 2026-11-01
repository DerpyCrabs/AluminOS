"""Pure admission/transform controls; requires the authenticated source fixture."""
import importlib.util,os,tempfile,unittest
from pathlib import Path
HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('modal_compile',HERE/'compile.py');recipe=importlib.util.module_from_spec(spec);spec.loader.exec_module(recipe)
spec2=importlib.util.spec_from_file_location('removal_compile',HERE/'removal.py');removal=importlib.util.module_from_spec(spec2);spec2.loader.exec_module(removal)
ROOT=HERE.parents[3]
class Recipe(unittest.TestCase):
 def setUp(self):
  self.source=Path(os.environ['DERP_MODAL_SOURCE']).resolve()
  self.sdk=ROOT/'artifacts/cxx/work'
 def test_exact_assignment_before_focus(self):
  original=self.source.read_text();shadow=recipe.patched(original)
  self.assertEqual(shadow.replace(recipe.AFTER,recipe.BEFORE),original)
  body=shadow[shadow.index('show_a_modal_dialog(HTMLDialogElement&'):]
  self.assertLess(body.index('subject.m_previously_focused_element ='),body.index('subject.run_dialog_focusing_steps();'))
 def test_wrong_source_rejected(self):
  with self.assertRaises(ValueError):recipe.patched(self.source.read_text()+'\n')
 def test_existing_or_sdk_output_rejected_before_writes(self):
  with self.assertRaises(ValueError):recipe.compile_member(self.source,self.sdk,self.source,HERE)
  with self.assertRaises(ValueError):recipe.compile_member(self.source,self.sdk,self.source,self.sdk/'modal-forbidden-output')
  self.assertFalse((self.sdk/'modal-forbidden-output').exists())
 def test_wrong_database_rejected_before_output(self):
  with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='modal-controls-')as directory:
   output=Path(directory)/'output'
   with self.assertRaises(ValueError):recipe.compile_member(self.source,self.sdk,self.source,output)
   self.assertFalse(output.exists())
 def test_removal_closed_source_set(self):
  original={n:(self.source.parent/n).read_text()for n in removal.PINS}
  with self.assertRaises(ValueError):removal.transform({n:t for n,t in original.items()if n!='Document.h'})
  with self.assertRaises(ValueError):removal.transform({**original,'extra.cpp':''})
 def test_each_removal_source_pin_rejects_mutation(self):
  original={n:(self.source.parent/n).read_text()for n in removal.PINS}
  for name in original:
   with self.subTest(source=name),self.assertRaises(ValueError):removal.transform({**original,name:original[name]+'\n'})
 def test_preserves_inherited_style_function(self):
  original={n:(self.source.parent/n).read_text()for n in removal.PINS}
  spec3=importlib.util.spec_from_file_location('style_contract',removal.INHERITED_PATH);style=importlib.util.module_from_spec(spec3);spec3.loader.exec_module(style)
  expected=style.function(removal.inherited_document(original['Document.cpp']))
  mutant=os.environ.get('DERP_REMOVAL_STYLE_MUTANT')
  actual=Path(mutant).read_text()if mutant else removal.transform(original)['Document.cpp']
  self.assertEqual(style.function(actual),expected)
if __name__=='__main__':unittest.main()
