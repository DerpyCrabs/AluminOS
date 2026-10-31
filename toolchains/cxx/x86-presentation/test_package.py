"""Closed replacement and compile-command controls; execute on mind."""
import copy
import importlib.util
from pathlib import Path
import socket
import unittest

spec=importlib.util.spec_from_file_location('x86_package',Path(__file__).with_name('package.py'))
package=importlib.util.module_from_spec(spec);spec.loader.exec_module(package)


class ReplacementPolicy(unittest.TestCase):
    def test_only_both_exact_unique_members_may_change(self):
        before=[{'name':'RenderingThread.cpp.o','sha256':'old-r'},{'name':'unrelated.o','sha256':'keep'},{'name':'Document.cpp.o','sha256':'old-d'}]
        after=copy.deepcopy(before);after[0]['sha256']='new-r';after[2]['sha256']='new-d'
        expected={'RenderingThread.cpp.o':'new-r','Document.cpp.o':'new-d'}
        package.validate_members(before,after,expected)
        for changed in (after[::-1],after[:-1],after+[after[0]],before,after[:1]+[{'name':'unrelated.o','sha256':'changed'}]+after[2:]):
            with self.assertRaises(ValueError):package.validate_members(before,changed,expected)
        with self.assertRaises(ValueError):package.validate_members(before,after,{'RenderingThread.cpp.o':'wrong','Document.cpp.o':'new-d'})
        with self.assertRaises(ValueError):package.validate_members(before+[before[0]],after+[after[0]],expected)

    def test_only_web_payload_changes_with_same_inputs_and_order(self):
        before=[{'name':'libentry.a','kind':'archive','sha256':'keep'},{'name':'liblagom-web.a','kind':'archive','sha256':'old'},{'name':'resources.tar','kind':'resources','sha256':'keep'}]
        after=copy.deepcopy(before);after[1]['sha256']='new';package.validate_rows(before,after)
        for changed in (before,after[::-1],after[:-1]):
            with self.assertRaises(ValueError):package.validate_rows(before,changed)
        for index,key,value in ((0,'sha256','wrong'),(2,'sha256','wrong'),(1,'kind','object'),(1,'extra','untracked')):
            changed=copy.deepcopy(after);changed[index][key]=value
            with self.assertRaises(ValueError):package.validate_rows(before,changed)

    def test_native_surface_or_changed_legacy_threshold_preimages_are_rejected(self):
        original=Path(__file__).resolve().parents[3]/'target/x86-presentation-originals03/RenderingThread.cpp'
        if not original.exists():self.skipTest('actual predecessor supplied separately for production tests')
        text=original.read_text()
        for bad in (text.replace('m_queued_rasterization_tasks > 1','m_queued_rasterization_tasks > 0'),text+'\n#define ALUMINOS_NATIVE_SURFACES 1\n'):
            with self.assertRaises(ValueError):package.prepare.renderer(bad)


if __name__=='__main__':
    if socket.gethostname()!='lunarempire':raise RuntimeError('x86 executable controls run on mind only')
    unittest.main()
