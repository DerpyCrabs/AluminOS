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


class NativeLayerEnumeration(unittest.TestCase):
    def test_empty_registry_and_real_driver_dispatch(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root=Path(__file__).resolve().parents[2]
        source=(root/'toolchains/mesa/nvk_native.c').read_text()
        production=source[source.index('static VkResult VKAPI_CALL native_instance_layers'):]
        driver=r'''
#include <stdint.h>
#include <assert.h>
#include <string.h>
#define VKAPI_CALL
#define VK_SUCCESS 0
typedef int VkResult;
typedef void* VkInstance;
typedef struct {unsigned sentinel;} VkLayerProperties;
typedef void (*PFN_vkVoidFunction)(void);
static void real_driver(void) {}
static PFN_vkVoidFunction nvk_GetInstanceProcAddr(VkInstance instance,const char* name) {
    assert(instance==(void*)42);
    return strcmp(name,"vkCreateDevice")==0 ? real_driver : 0;
}
'''+production+r'''
int main(void) {
    typedef VkResult (*Enumerate)(uint32_t*,VkLayerProperties*);
    Enumerate enumerate=(Enumerate)aluminos_nvk_instance_proc(0,"vkEnumerateInstanceLayerProperties");
    assert(enumerate);
    uint32_t count=99;assert(enumerate(&count,0)==VK_SUCCESS&&count==0);
    VkLayerProperties untouched={123};count=1;
    assert(enumerate(&count,&untouched)==VK_SUCCESS&&count==0&&untouched.sentinel==123);
    assert(aluminos_nvk_instance_proc((void*)42,"vkCreateDevice")==real_driver);
    assert(!aluminos_nvk_instance_proc((void*)42,"vkNotImplemented"));
}
'''
        parent=root/'target/skia-layer-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent));(out/'test.c').write_text(driver)
        subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror',str(out/'test.c'),'-o',str(out/'test')],check=True)
        subprocess.run([str(out/'test')],check=True)

class NativeImageOwnership(unittest.TestCase):
    def test_production_import_release_and_upload(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root=Path(__file__).resolve().parents[2]
        mesa=root/'toolchains/mesa'
        source=(mesa/'nvk_native_scene.c').read_text()
        texture=(mesa/'nvk_native_texture.h').read_text()
        types=texture[texture.index('struct aluminos_nvk_texture {'):texture.index('VkResult aluminos_nvk_texture_create')]
        types+=source[source.index('struct aluminos_nvk_surface {'):source.index('struct aluminos_nvk_scene {')]
        production=source[source.index('static void destroy_surface('):source.index('void aluminos_nvk_scene_destroy(')]
        production+=source[source.index('VkResult aluminos_nvk_scene_import('):source.index('VkResult aluminos_nvk_scene_submit(')]
        fixture=(mesa/'fixtures/scene/import.c').read_text().replace('/* TYPES */',types).replace('/* PRODUCTION */',production)
        parent=root/'target/skia-image-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent));(out/'test.c').write_text(fixture)
        candidates=[Path('/usr/include'),Path.home()/'Projects/AluminOS-cxx-entry/native-source/skia/include/third_party/vulkan',root/'target/skia-vulkan-research/skia/include/third_party/vulkan']
        headers=next((p for p in candidates if (p/'vulkan/vulkan.h').is_file()),None)
        self.assertIsNotNone(headers,'Vulkan headers required for native image ownership regression')
        subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror','-I'+str(mesa),'-I'+str(headers),str(out/'test.c'),'-o',str(out/'test')],check=True)
        subprocess.run([str(out/'test')],check=True)

if __name__=='__main__':unittest.main()
