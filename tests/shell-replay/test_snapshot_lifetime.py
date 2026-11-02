"""Execute ShellView's actual backing-store and paint lifecycle callbacks.

The harness substitutes bitmap/refcount and native ABI dependencies, not the
callback body. Real native copy/isolation and release behavior have separate
browser-services Rust tests.
"""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]

HARNESS = r'''
#include <cassert>
#include <cstdint>
#include <functional>
#include <memory>
#include <utility>
#include <vector>
using i32 = int32_t;
namespace Trace { enum Kind { PaintReady }; void record(Kind,uint64_t,uint64_t) {} }
template<class T> using NonnullRefPtr = std::shared_ptr<T>;
template<class T> struct RefPtr : std::shared_ptr<T> {
    using std::shared_ptr<T>::shared_ptr;
    RefPtr(std::shared_ptr<T> p) : std::shared_ptr<T>(std::move(p)) {}
    NonnullRefPtr<T> release_nonnull() { assert(*this); return std::move(*this); }
};
namespace Gfx {
struct IntRect {};
enum class BitmapFormat { BGRA8888 };
enum class AlphaType { Premultiplied };
struct Bitmap {
    std::vector<uint8_t> pixels {3, 2, 1, 255};
    uint8_t* scanline_u8(int) { return pixels.data(); }
    int width() const { return 1; }
    int height() const { return 1; }
    size_t pitch() const { return 4; }
    BitmapFormat format() const { return BitmapFormat::BGRA8888; }
    AlphaType alpha_type() const { return AlphaType::Premultiplied; }
};
struct ShareableBitmap {
    RefPtr<Bitmap> value;
    RefPtr<Bitmap> bitmap() const { return value; }
};
}
#define VERIFY(x) assert(x)
template<class... T> void dbgln(char const*, T&&...) {}
constexpr uint32_t ALUMINOS_BROWSER_BGRA8888 = 1;
constexpr uint32_t ALUMINOS_BROWSER_PREMULTIPLIED = 1;
struct Frame {
    uint64_t view;
    uint8_t const* pixels;
    uint32_t width, height;
    size_t stride;
    uint32_t format, alpha;
    void* owner;
    void (*release)(void*);
};
static Gfx::Bitmap* expected;
static int presents, releases, acknowledgements;
static bool reject;
static bool expect_publication = true, native_returned;
static std::vector<uint8_t> owned;
static std::function<void()> stores_retained;
static std::function<void()> rendering_requested;
void aluminos_browser_v1_assert_owner_thread() {}
void aluminos_browser_v1_present(Frame f) {
    ++presents;
    assert(f.view == 2 && f.pixels == expected->pixels.data());
    assert(f.width == 1 && f.height == 1 && f.stride == 4);
    assert(f.format == 1 && f.alpha == 1 && f.owner && f.release);
    auto& ref = *static_cast<NonnullRefPtr<Gfx::Bitmap>*>(f.owner);
    assert(ref.get() == expected && ref.use_count() == 2);
    // Same synchronous ownership sequence as consume_frame: processing first,
    // foreign release second, return last, including ordinary rejection.
    if (!reject) owned.assign(f.pixels, f.pixels + f.stride * f.height);
    f.release(f.owner);
    ++releases;
    native_returned = true;
}
struct Traversable {
    bool needs_repaint = false;
    void set_needs_repaint() {
        assert(stores_retained);
        stores_retained();
        needs_repaint = true;
    }
    void ready_to_paint() {
        assert(releases == presents);
        assert(!expect_publication || native_returned);
        ++acknowledgements;
    }
};
struct Page {
    Traversable t;
    Traversable* top_level = &t;
    bool top_level_traversable_is_initialized() const { return top_level != nullptr; }
    Traversable* top_level_traversable() { return top_level; }
};
namespace Web::HTML {
struct EventLoop {
    int rendering_tasks = 0;
    void queue_task_to_update_the_rendering() {
        assert(rendering_requested);
        rendering_requested();
        ++rendering_tasks;
    }
};
EventLoop& main_thread_event_loop() { static EventLoop loop; return loop; }
}
class ShellView {
public:
    bool m_open = true;
    uint64_t m_id = 2;
    int m_front_id = 10, m_back_id = 11;
    RefPtr<Gfx::Bitmap> m_front {std::make_shared<Gfx::Bitmap>()};
    RefPtr<Gfx::Bitmap> m_back {std::make_shared<Gfx::Bitmap>()};
    Page p;
    Page* m_page = &p;
    Page& page() { return p; }
    void page_did_allocate_backing_stores(i32, Gfx::ShareableBitmap, i32, Gfx::ShareableBitmap);
    void page_did_paint(Gfx::IntRect const&, i32);
};
'''

CHECKS = r'''
int main() {
    ShellView view;
    for (int id : {10, 11}) {
        expected = id == 10 ? view.m_front.get() : view.m_back.get();
        auto original = expected->pixels;
        native_returned = false;
        view.page_did_paint({}, id);
        assert(presents == acknowledgements && releases == presents);
        assert(owned == original);
        expected->pixels[0] = 99; // Renderer may reuse only after the ACK.
        assert(owned == original); // Native owned image remains isolated.
        assert((id == 10 ? view.m_front.use_count() : view.m_back.use_count()) == 1);
    }
    reject = true;
    native_returned = false;
    expected = view.m_front.get();
    view.page_did_paint({}, 10);
    assert(presents == 3 && releases == 3 && acknowledgements == 3);
    assert(view.m_front.use_count() == 1);
    expect_publication = false;
    view.page_did_paint({}, 9); // Superseded backing-store ID.
    assert(presents == 3 && releases == 3 && acknowledgements == 4);
    view.m_open = false;
    view.page_did_paint({}, 10);
    assert(presents == 3 && acknowledgements == 4);

    // A shrink timer replaced stores while an older frame was queued. There
    // is no DOM change: allocation itself must request the ordinary repaint.
    view.m_open = true;
    stores_retained = [&] {
        assert(view.m_front_id == 12 && view.m_back_id == 13);
        assert(view.m_front && view.m_back);
        assert(view.m_front->pixels[0] == 3 && view.m_back->pixels[0] == 3);
    };
    rendering_requested = [&] {
        stores_retained();
        assert(view.p.t.needs_repaint);
    };
    auto allocate = [&] {
        view.page_did_allocate_backing_stores(12,
            {RefPtr<Gfx::Bitmap>(std::make_shared<Gfx::Bitmap>())}, 13,
            {RefPtr<Gfx::Bitmap>(std::make_shared<Gfx::Bitmap>())});
    };
    allocate();
    assert(view.p.t.needs_repaint);
    assert(Web::HTML::main_thread_event_loop().rendering_tasks == 1);
    view.page_did_paint({}, 10);
    assert(presents == 3 && acknowledgements == 5);
    // Model an ordinary rendering opportunity consuming the requested repaint.
    assert(view.p.t.needs_repaint);
    view.p.t.needs_repaint = false;
    reject = false;
    expect_publication = true;
    native_returned = false;
    expected = view.m_back.get();
    view.page_did_paint({}, 13);
    assert(presents == 4 && releases == 4 && acknowledgements == 6);
    assert(owned == expected->pixels && view.m_back.use_count() == 1);

    view.m_page = nullptr;
    allocate();
    assert(Web::HTML::main_thread_event_loop().rendering_tasks == 1);
    view.m_page = &view.p;
    view.p.top_level = nullptr;
    allocate();
    assert(Web::HTML::main_thread_event_loop().rendering_tasks == 1);
    view.p.top_level = &view.p.t;
    view.m_open = false;
    allocate();
    assert(Web::HTML::main_thread_event_loop().rendering_tasks == 1);
}
'''


class SnapshotLifetime(unittest.TestCase):
    def test_actual_callbacks_repaint_replaced_stores_and_release_before_ack(self):
        compiler = shutil.which('c++')
        self.assertIsNotNone(compiler, 'C++ compiler required for callback regression')
        source = (ROOT / 'personality/browser-shell/ShellView.cpp').read_text()
        begin = source.index('void ShellView::page_did_allocate_backing_stores(')
        paint = source.index('void ShellView::page_did_paint(', begin)
        end = source.index('\nvoid ShellView::', paint + 1)
        artifact_root = ROOT / 'target/shell-snapshot-lifetime'
        artifact_root.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=artifact_root) as directory:
            directory = Path(directory)
            fixture = directory / 'callback.cpp'
            fixture.write_text(HARNESS + source[begin:end] + CHECKS)
            binary = directory / 'callback'
            subprocess.run([compiler, '-std=c++20', '-Wall', '-Wextra', '-Werror',
                            str(fixture), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True)


if __name__ == '__main__':
    unittest.main()
