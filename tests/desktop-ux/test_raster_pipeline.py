"""Execute SDK pixel bit casts and prevent out-of-line copies from returning."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/'personality/browser-shell'))
import raster_pipeline

class RasterPipeline(unittest.TestCase):
    def test_driver_arguments_are_data(self):
        self.assertEqual(raster_pipeline.driver_flags("a=['clang++', '-ffreestanding']"), ['clang++', '-ffreestanding'])
        for text in ("a=make_flags()", "a=['clang']; a=['other']", "a='clang'", "other=[]"):
            with self.assertRaises((ValueError, TypeError)):
                raster_pipeline.driver_flags(text)

    @unittest.skipUnless(os.environ.get('ALUMINOS_SKIA_SOURCE'), 'explicit SDK Skia source required')
    def test_bit_casts_are_exact_without_copy_calls(self):
        source = Path(os.environ['ALUMINOS_SKIA_SOURCE'])
        fixtures = ROOT/'tests/desktop-ux/fixtures/raster'
        parent = ROOT/'target/raster-pipeline-tests'
        parent.mkdir(parents=True, exist_ok=True)
        output = Path(tempfile.mkdtemp(dir=parent))
        compiler = os.environ.get('CXX', 'clang++')
        patched = output/'headers/src/base/SkUtils.h'
        patched.parent.mkdir(parents=True)
        original = source/'src/base/SkUtils.h'
        self.assertEqual(raster_pipeline.sha(original), raster_pipeline.HEADERS['src/base/SkUtils.h'][0])
        patched.write_text(raster_pipeline.patch_header(original.read_text(), 2))
        for name, flags in [('original', []), ('optimized', ['-I'+str(output/'headers')])]:
            obj = output/(name+'.o')
            subprocess.run([compiler, '-std=c++20', '-O3', '-ffreestanding', *flags,
                            '-I'+str(source), '-c', str(fixtures/'bit_cast.cpp'), '-o', str(obj)], check=True)
            undefined = subprocess.check_output(['nm', '-u', str(obj)], text=True)
            self.assertEqual('memcpy' in undefined, name == 'original', undefined)
            binary = output/name
            subprocess.run([compiler, str(fixtures/'check.cpp'), str(obj), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True)

if __name__ == '__main__': unittest.main()
