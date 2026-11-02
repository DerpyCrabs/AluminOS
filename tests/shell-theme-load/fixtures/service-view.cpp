#include <cassert>
#include <memory>
#define VERIFY(value) assert(value)
#define TRY(value) do { if ((value).failed) return { true }; } while (0)
namespace JS { struct VM {}; }
namespace URL { inline int about_blank() { return 0; } }
namespace Web {
namespace WebIDL { template<class T> struct ExceptionOr { bool failed = false; }; }
namespace HTML {
enum class VisibilityState { Visible };
struct TraversableNavigable {
    static inline bool fail = false;
    bool visible = false;
    void set_system_visibility_state(VisibilityState) { visible = true; }
    template<class T> static WebIDL::ExceptionOr<void> create_a_fresh_top_level_traversable(T&, int) { return { fail }; }
};
}
struct Page {
    HTML::TraversableNavigable traversable;
    template<class T> static std::unique_ptr<Page> create(JS::VM&, T&) { return std::make_unique<Page>(); }
    auto* top_level_traversable() { return &traversable; }
};
}
struct Screen { int size() { return 1; } };
struct Pulse { int added = 0; void add(int) { ++added; } } s_render_pulse;
struct ShellView {
    bool m_displayed;
    std::unique_ptr<Web::Page> m_page;
    Screen m_screen;
    int m_id = 4, allocations = 0;
    explicit ShellView(bool displayed) : m_displayed(displayed) {}
    void resize(int) { ++allocations; }
    Web::WebIDL::ExceptionOr<void> initialize_page(JS::VM&);
};
#include "service-view.inc"
int main() {
    JS::VM vm;
    ShellView service(false), window(true);
    if (service.initialize_page(vm).failed || !service.m_page) return 1;
    if (service.allocations || service.m_page->traversable.visible || s_render_pulse.added) return 2;
    if (window.initialize_page(vm).failed || window.allocations != 1 || !window.m_page->traversable.visible || s_render_pulse.added != 1) return 3;
    Web::HTML::TraversableNavigable::fail = true;
    ShellView failed(true);
    if (!failed.initialize_page(vm).failed || failed.allocations || s_render_pulse.added != 1) return 4;
}
