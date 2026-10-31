#include <cassert>
#include <cstdint>
#include <cstdio>
#include <deque>
#include <functional>
#include <memory>
#include <optional>
#include <variant>
#include <utility>
#define ALUMINOS_NATIVE_SURFACES 1
using i32 = int32_t;
using std::move;
template<typename T> using Optional = std::optional<T>;
template<class... F> struct Visitor : F... { using F::operator()...; };
template<class... F> Visitor(F...) -> Visitor<F...>;
struct Surface { int identity; };
struct SurfaceRef {
    Surface* value = nullptr;
    Surface* ptr() const { return value; }
    Surface& operator*() const { assert(value); return *value; }
    explicit operator bool() const { return value; }
};
namespace Gfx {
struct IntRect { int width = 0, height = 0; };
enum class BitmapFormat { BGRA8888 };
enum class AlphaType { Premultiplied };
struct Bitmap {
    struct Size { int width, height; };
    struct Result { std::shared_ptr<Bitmap> release_value() { return std::make_shared<Bitmap>(); } };
    static Result create_wrapper(BitmapFormat, AlphaType, Size, size_t, uint8_t*) {
        return {};
    }
};
struct PaintingSurface {
    static std::unique_ptr<PaintingSurface> wrap_bitmap(Bitmap&) { return std::make_unique<PaintingSurface>(); }
    void flush() {}
};
}
namespace Painting { struct ScrollStateSnapshotByDisplayList { explicit ScrollStateSnapshotByDisplayList(int) {} }; }
namespace Threading {
struct Mutex {};
struct MutexLocker { explicit MutexLocker(Mutex&) {} };
struct ConditionVariable {
    std::function<void()> on_wait;
    void wait() { assert(on_wait); on_wait(); }
};
}
struct UpdateDisplayListCommand { Optional<int> display_list; int scroll_state_snapshot; };
struct UpdateBackingStoresCommand { SurfaceRef front_store, back_store; i32 front_bitmap_id, back_bitmap_id; };
struct ScreenshotCommand { std::unique_ptr<Gfx::PaintingSurface> target_surface; std::function<void()> callback; };
struct CompositorCommand {
    std::variant<UpdateDisplayListCommand, UpdateBackingStoresCommand, ScreenshotCommand> data;
    template<class... F> void visit(F&&... f) { std::visit(Visitor { std::forward<F>(f)... }, data); }
};
struct Queue {
    std::deque<CompositorCommand> values;
    bool is_empty() const { return values.empty(); }
    CompositorCommand dequeue() { auto result = move(values.front()); values.pop_front(); return result; }
};
static uintptr_t expected_producer;
static int writes, finishes;
struct Lease { uint64_t handle; uint32_t width, height; size_t stride; uint8_t* pixels; };
Lease aluminos_surface_v1_begin(uintptr_t producer) {
    // The previous front is still held by the desktop. The selected replacement
    // must be consumed before raster begins; ACK does not release that reader.
    assert(producer == expected_producer && "write attempted on superseded retained backing");
    ++writes;
    static uint8_t pixel[4];
    return {1, 1, 1, 4, pixel};
}
void aluminos_surface_v1_finish(uint64_t handle) { assert(handle == 1); ++finishes; }
struct Player { template<class... T> void execute(T&&...) {} };
struct Renderer {
    Threading::Mutex m_mutex;
    Threading::ConditionVariable m_command_ready, m_ready_to_paint;
    Queue m_command_queue;
    bool m_needs_present = true, m_exit = false;
    Optional<int> m_cached_display_list {1};
    int m_queued_rasterization_tasks = 1, m_cached_scroll_state_snapshot = 0;
    Gfx::IntRect m_pending_viewport_rect {640, 480};
    struct Backing {
        SurfaceRef front_store, back_store;
        i32 front_bitmap_id = 0, back_bitmap_id = 1;
        bool is_valid() const { return bool(front_store) && bool(back_store); }
        void swap() { std::swap(front_store, back_store); std::swap(front_bitmap_id, back_bitmap_id); }
    } m_backing_stores;
    std::unique_ptr<Player> m_skia_player = std::make_unique<Player>();
    std::function<void(Gfx::IntRect, i32)> m_presentation_callback;
    template<class F> void invoke_on_main_thread(F callback) { callback(); m_exit = true; }
#include "loop.inc"
};
int main() {
    for (bool multiple_replacements : {false, true}) {
    for (bool newer_viewport : {false, true}) {
        Surface old_front {0}, old_back {1}, next_front {2}, next_back {3}, final_front {4}, final_back {5};
        Renderer renderer;
        renderer.m_backing_stores.front_store = {&old_front};
        renderer.m_backing_stores.back_store = {&old_back};
        expected_producer = reinterpret_cast<uintptr_t>(multiple_replacements ? &final_back : &next_back);
        int waits = 0, callbacks = 0;
        renderer.m_ready_to_paint.on_wait = [&] {
            assert(++waits == 1);
            // Main owner allocated replacement stores while the renderer was
            // waiting. Its queued old callback still decrements the task count.
            renderer.m_command_queue.values.push_back({UpdateBackingStoresCommand {{&next_front}, {&next_back}, 2, 3}});
            if (multiple_replacements) {
                renderer.m_command_queue.values.push_back({UpdateDisplayListCommand {2, 1}});
                renderer.m_command_queue.values.push_back({UpdateBackingStoresCommand {{&final_front}, {&final_back}, 4, 5}});
            }
            if (newer_viewport) {
                renderer.m_pending_viewport_rect = {800, 600};
                renderer.m_needs_present = true;
            }
            --renderer.m_queued_rasterization_tasks;
        };
        renderer.m_presentation_callback = [&](Gfx::IntRect viewport, i32 id) {
            assert(++callbacks == 1 && id == (multiple_replacements ? 5 : 3));
            assert(viewport.width == (newer_viewport ? 800 : 640));
            assert(viewport.height == (newer_viewport ? 600 : 480));
        };
        renderer.compositor_loop();
        assert(waits == 1 && callbacks == 1 && renderer.m_command_queue.is_empty());
        assert(renderer.m_queued_rasterization_tasks == 1);
    }
    }
    assert(writes == 4 && finishes == 4);
    puts("PASS compositor replacement handoff");
}
