#pragma once
#include <LibWeb/Page/Page.h>
#include <LibGC/Weak.h>
#include <AK/HashTable.h>
#include "Profile.h"
#include <LibCore/Timer.h>
#include <aluminos/interaction-v1.h>
#include <LibWebView/CookieJar.h>
#include <LibWebView/StorageJar.h>

namespace Web::HTML { class FormAssociatedTextControlElement; }

namespace AluminOSShell {
class InteractionState;
// UI-only fork of the native PageClient. The primary keeps NativeView unchanged;
// additional views use this client in the same VM.
// A real in-process PageClient. Caller roots this GC object for the lifetime of
// its view and supplies the actual system palette/viewport. No helper process.
class ShellView final : public Web::PageClient {
    GC_CELL(ShellView, Web::PageClient);
    GC_DECLARE_ALLOCATOR(ShellView);
public:
    using InstallBindings = void (*)(JS::Realm&, JS::Object&, u64 view_id);
    ShellView(u64 id, Gfx::Palette, Web::DevicePixelRect, InstallBindings, ViewProfile const* = nullptr, bool displayed = true);
    virtual void page_did_create_new_document(Web::DOM::Document&) override;
    virtual void page_did_start_network_request(u64, URL::URL const&, ByteString const&, Vector<HTTP::Header> const&, ReadonlyBytes, Optional<String>) override;
    virtual void page_did_finish_network_request(u64, u64, Requests::RequestTimingInfo const&, Optional<Requests::NetworkError> const&) override;

    Web::WebIDL::ExceptionOr<void> initialize_page(JS::VM&);
    void resize(Web::DevicePixelSize);
    void close();
    void interaction_focus_will_change(Web::DOM::Document&);
    void interaction_control_will_change(Web::HTML::FormAssociatedTextControlElement&);
    uint32_t interaction_focus(bool);
    uint32_t interaction_sync();
    uint32_t interaction_key(AluminosInteractionKeyEvent);
    uint32_t interaction_cancel();
    uint32_t interaction_snapshot(AluminosInteractionFrontendState&);

    virtual void page_did_request_context_menu(Web::CSSPixelPoint) override;
    virtual void page_did_request_link_context_menu(Web::CSSPixelPoint,URL::URL const&,ByteString const&,unsigned) override;
    virtual void page_did_request_image_context_menu(Web::CSSPixelPoint,URL::URL const&,ByteString const&,unsigned,Optional<Gfx::Bitmap const*>) override;
    virtual ~ShellView() override;
    bool rendering_retired() const {return !m_open && !m_retiring_navigable;}
    virtual u64 id() const override { return m_id; }
    virtual Web::Page& page() override { return *m_page; }
    virtual Web::Page const& page() const override { return *m_page; }
    virtual bool is_connection_open() const override { return m_open; }
    virtual Gfx::Palette palette() const override { return m_palette; }
    virtual Web::DevicePixelRect screen_rect() const override { return m_screen; }
    virtual double zoom_level() const override { return 1; }
    virtual double device_pixel_ratio() const override { return 1; }
    virtual double device_pixels_per_css_pixel() const override { return 1; }
    virtual Web::CSS::PreferredColorScheme preferred_color_scheme() const override { return Web::CSS::PreferredColorScheme::Light; }
    virtual Web::CSS::PreferredContrast preferred_contrast() const override { return Web::CSS::PreferredContrast::NoPreference; }
    virtual Web::CSS::PreferredMotion preferred_motion() const override { return Web::CSS::PreferredMotion::NoPreference; }
    virtual size_t screen_count() const override { return 1; }
    virtual Queue<Web::QueuedInputEvent>& input_event_queue() override { return m_inputs; }
    virtual void report_finished_handling_input_event(u64, Web::EventResult) override;
    virtual void request_file(Web::FileRequest) override;
    virtual Web::DisplayListPlayerType display_list_player_type() const override { return Web::DisplayListPlayerType::SkiaCPU; }
    virtual bool is_headless() const override { return false; }
    virtual void page_did_allocate_backing_stores(i32, Gfx::ShareableBitmap, i32, Gfx::ShareableBitmap) override;
    virtual void page_did_paint(Gfx::IntRect const&, i32) override;
    virtual void page_did_request_alert(String const&) override;
    virtual void page_did_request_confirm(String const&) override;
    virtual void page_did_request_prompt(String const&, String const&) override;
    virtual String page_did_request_cookie(URL::URL const& u, Web::Cookie::Source s) override { return cookies().get_cookie(u, s); }
    virtual void page_did_set_cookie(URL::URL const& u, Web::Cookie::ParsedCookie const& c, Web::Cookie::Source s) override { cookies().set_cookie(u, c, s); }
    virtual void page_did_update_cookie(Web::Cookie::Cookie const& c) override { cookies().update_cookie(c); }
    virtual Optional<String> page_did_request_storage_item(Web::StorageAPI::StorageEndpointType e, String const& s, String const& k) override { return storage(e).get_item(e, s, k); }
    virtual WebView::StorageSetResult page_did_set_storage_item(Web::StorageAPI::StorageEndpointType e, String const& s, String const& k, String const& v) override { return storage(e).set_item(e, s, k, v); }
    virtual void page_did_remove_storage_item(Web::StorageAPI::StorageEndpointType e, String const& s, String const& k) override { storage(e).remove_item(e, s, k); }
    virtual Vector<String> page_did_request_storage_keys(Web::StorageAPI::StorageEndpointType e, String const& s) override { return storage(e).get_all_keys(e, s); }
    virtual void page_did_clear_storage(Web::StorageAPI::StorageEndpointType e, String const& s) override { storage(e).clear_storage_key(e, s); }
    // Typed local callbacks. Frontend must retain callback captures while view is
    // alive; calls run on owner thread. Errors must be visible to the caller.
    Function<void(Error const&)> on_error;
    Function<void(Web::EventResult)> on_input_finished;
    Function<void(Utf16String const&)> on_title;
    Function<void(URL::URL const&)> on_url;
    virtual void page_did_change_title(Utf16String const& s) override { if (on_title) on_title(s); }
    virtual void page_did_change_url(URL::URL const& u) override { if (on_url) on_url(u); }
private:
    WebView::CookieJar& cookies() {return m_profile?*m_profile->cookies:*m_cookies;}
    WebView::StorageJar& storage(Web::StorageAPI::StorageEndpointType type) {
        return m_profile && type==Web::StorageAPI::StorageEndpointType::LocalStorage?*m_profile->local_storage:*m_storage;
    }
    bool m_displayed;
    ViewProfile const* m_profile;
    GC::Weak<Web::HTML::Navigable> m_retiring_navigable;
    virtual void visit_edges(JS::Cell::Visitor&) override;
    u64 m_id;
    Gfx::Palette m_palette;
    Web::DevicePixelRect m_screen;
    GC::Ptr<Web::Page> m_page;
    Queue<Web::QueuedInputEvent> m_inputs;
    HashTable<u64> m_network_requests;
    NonnullOwnPtr<WebView::CookieJar> m_cookies;
    NonnullOwnPtr<WebView::StorageJar> m_storage;
    RefPtr<Gfx::Bitmap> m_front, m_back;
    i32 m_front_id { -1 }, m_back_id { -1 };
    bool m_open { true };
    InstallBindings m_install;
    OwnPtr<InteractionState> m_interaction;
};
}
