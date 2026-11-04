import json
import unittest
from build_skia import profile

class SkiaProfile(unittest.TestCase):
    def base(self):
        return dict(target_os='aluminos',target_cpu='x64',is_component_build=False,
                    cc='/sdk/cc',cxx='/sdk/cxx',ar='/sdk/ar',
                    extra_cflags=['-fno-pic','-fno-pie'],skia_use_fontconfig=True,
                    skia_use_freetype=True,skia_enable_ganesh=False,skia_use_vulkan=False)
    def parse(self,values):
        return profile(''.join(f'{k} = {json.dumps(v)}\n' for k,v in values.items()))
    def test_preserve_native_flags_and_fonts_enable_only_ganesh_vulkan(self):
        base=self.base();result=self.parse(base)
        for key in ('cc','cxx','ar','extra_cflags','skia_use_fontconfig','skia_use_freetype'):
            self.assertEqual(result[key],base[key])
        self.assertTrue(result['skia_enable_ganesh']);self.assertTrue(result['skia_use_vulkan'])
        for key in ('skia_enable_graphite','skia_use_gl','skia_use_vma','skia_enable_spirv_validation'):
            self.assertFalse(result[key])
    def test_reject_host_target_shared_library_and_implicit_tools(self):
        for key,value in [('target_os','linux'),('target_cpu','arm64'),('is_component_build',True),('cc','clang')]:
            base=self.base();base[key]=value
            with self.assertRaises(ValueError):self.parse(base)

if __name__=='__main__':unittest.main()
