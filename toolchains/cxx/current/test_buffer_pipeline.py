"""Check native backing-store overlap using the prepared production methods."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from test_gpu_maintenance import function

SOURCE = Path(sys.argv.pop(1)) if len(sys.argv) > 1 else Path('target/ladybird-upgrade/prepared-current/ladybird')


class BufferPipeline(unittest.TestCase):
    def test_retained_frames_leave_a_target_without_early_reuse(self):
        source = (SOURCE / 'Services/Compositor/BackingStoreManager.cpp').read_text()
        methods = '\n'.join(function(source, name) for name in (
            'static size_t backing_store_count_for(',
            'bool BackingStoreManager::store_can_be_rendered_into(',
            'Optional<BackingStoreManager::RenderTarget> BackingStoreManager::acquire_render_target(',
            'void BackingStoreManager::complete_rendering(',
            'bool BackingStoreManager::release_buffer('))
        fixture = r'''
#include <cassert>
#include <cstddef>
#include <optional>
#include <vector>
using i32=int;
#define VERIFY assert
template<class T> struct Optional:std::optional<T> {
    using std::optional<T>::optional;
    Optional& operator=(T value){this->emplace(value);return *this;}
    void clear(){this->reset();}
};
namespace Gfx {
struct IntRect {int bits=0;void unite(IntRect r){bits|=r.bits;}};
struct PaintingSurface {};
}
struct BackingStoreManager {
    enum class GpuSharing {Disallowed,Allowed,NativeSurfaces};
    enum class BufferState {Available,Rendering,Presented};
    struct BackingStore {
        Gfx::PaintingSurface* surface;
        int bitmap_id;
        BufferState state=BufferState::Available;
        Gfx::IntRect accumulated_damage;
        bool was_rendered_into_since_last_retirement_check=false;
        bool was_presented_to_client=false;
    };
    struct RenderTarget {Gfx::PaintingSurface& surface;int bitmap_id;Gfx::IntRect damage_rect;};
    std::vector<BackingStore> m_backing_stores;
    Optional<size_t> m_rendering_store_index,m_latest_rendered_store_index;
    static bool published_surface_is_in_use(BackingStore const&){return false;}
    static bool store_can_be_rendered_into(BackingStore const&);
    Optional<RenderTarget> acquire_render_target(Gfx::IntRect);
    void complete_rendering(i32,bool);
    bool release_buffer(i32);
};
METHODS
int main(){
    using B=BackingStoreManager;using G=B::GpuSharing;
    assert(backing_store_count_for(false,G::NativeSurfaces)==2);
    assert(backing_store_count_for(true,G::Disallowed)==2);
    assert(backing_store_count_for(true,G::Allowed)==2);
    B pool;Gfx::PaintingSurface surfaces[3];
    auto count=backing_store_count_for(true,G::NativeSurfaces);
    assert(count==3);
    for(size_t i=0;i<count;++i)pool.m_backing_stores.push_back({&surfaces[i],int(i)});
    // Current scene and its replacement may both be retained by GPU work.
    auto first=pool.acquire_render_target({1});assert(first);pool.complete_rendering(first->bitmap_id,true);
    auto next=pool.acquire_render_target({2});assert(next);pool.complete_rendering(next->bitmap_id,true);
    auto third=pool.acquire_render_target({4});assert(third);
    assert(third->bitmap_id!=first->bitmap_id&&third->bitmap_id!=next->bitmap_id);
    assert(third->damage_rect.bits==7); // Unused target repairs all intervening damage.
    pool.complete_rendering(third->bitmap_id,true);
    assert(!pool.acquire_render_target({8})); // Never overwrite a retained publication.
    assert(pool.release_buffer(first->bitmap_id));
    assert(!pool.release_buffer(first->bitmap_id));
    auto reused=pool.acquire_render_target({16});assert(reused);
    assert(reused->bitmap_id==first->bitmap_id&&reused->damage_rect.bits==30);
}
'''.replace('METHODS', methods)
        with tempfile.TemporaryDirectory(prefix='aluminos-buffer-pipeline-') as directory:
            path = Path(directory)
            (path / 'test.cpp').write_text(fixture)
            subprocess.run(['c++', '-std=c++20', '-Wall', '-Wextra', '-Werror', '-Wno-missing-field-initializers', str(path / 'test.cpp'), '-o', str(path / 'test')], check=True)
            subprocess.run([str(path / 'test')], check=True)


if __name__ == '__main__':
    unittest.main()
