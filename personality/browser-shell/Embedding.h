#pragma once
#include "Bindings.h"
#include "Profile.h"
#include "ViewMetadata.h"
#include <AK/String.h>
#include <LibGC/Ptr.h>
#include <LibWeb/Forward.h>
#include <aluminos/interaction-v1.h>
#include <stddef.h>
#include <stdint.h>
extern "C" {
// Engine is initialized exactly once by the unchanged browser startup first.
// Methods run on owner, outside native borrows; installer has component lifetime.
uint32_t aluminos_shell_v1_create(uint64_t view, uint32_t width, uint32_t height,
    const uint8_t* html, size_t length, AluminOSShell::InstallBindings);
uint32_t aluminos_shell_v1_close(uint64_t view);
void aluminos_shell_v1_configure_ready(uint64_t id);
uint32_t aluminos_shell_v1_resize(uint64_t view, uint32_t width, uint32_t height);
uint32_t aluminos_shell_v1_key(uint64_t view, uint32_t down, uint32_t key, uint32_t modifiers, uint32_t scalar, uint32_t repeat);
uint32_t aluminos_shell_v1_pointer(uint64_t view, uint32_t kind, int32_t x, int32_t y, uint32_t button, uint32_t buttons, uint32_t modifiers, int32_t wheel_x, int32_t wheel_y);
}
extern "C" void aluminos_shell_v1_notify(uint64_t view);
extern "C" uint32_t aluminos_shell_v1_load_url(uint64_t view,const uint8_t* url,size_t length);

extern "C" uint32_t aluminos_shell_v1_stopped(uint64_t view);

extern "C" uint32_t aluminos_shell_v1_create_profile(uint64_t view,uint32_t width,uint32_t height,
    const uint8_t* html,size_t length,AluminOSShell::InstallBindings,AluminOSShell::ViewProfile const*);
extern "C" uint32_t aluminos_shell_v1_open_url(uint64_t view,uint32_t width,uint32_t height,
    const uint8_t* url,size_t length,AluminOSShell::InstallBindings,AluminOSShell::ViewProfile const*);
extern "C" void aluminos_shell_v1_collect_retired();
extern "C" void aluminos_shell_v1_forget_stopped(uint64_t view);

// Producer state is about THIS fresh factory attempt. The caller must own a
// previously unused Registry ViewId; rejection never grants authority over an
// already existing client with that ID. 0=NeverStarted,1=Running,2=Draining.
struct AluminosShellOpenResult {uint32_t status;uint32_t producer_state;};
extern "C" AluminosShellOpenResult aluminos_shell_v1_open_url_result(uint64_t view,uint32_t width,uint32_t height,
    const uint8_t* url,size_t length,AluminOSShell::InstallBindings,AluminOSShell::ViewProfile const*, bool displayed = true);

// Owner-only call into the live view's active realm. Callback is static and
// returns its own admission/error status; no native borrow/mask may span it.
extern "C" uint32_t aluminos_shell_v1_request_close(uint64_t view,uint32_t (*invoke)(uint64_t,JS::VM&));

// Called only after the outer engine pump returns to its Rust owner boundary,
// outside all JS callbacks, native borrows and allocator masks. collect_retired
// requests work; stopped remains false until collection/join/FIFO drain finish.
extern "C" void aluminos_shell_v1_collect_retired_at_boundary();

extern "C" uint32_t aluminos_shell_v1_retirement_due();

extern "C" uint32_t aluminos_shell_v1_interaction_focus(uint64_t view,uint32_t active);
// 0 adopts one owned key; 12 is pre-admission BUSY and changes nothing.
extern "C" uint32_t aluminos_shell_v1_dispatch_key(uint64_t view,uint32_t key,uint32_t modifiers,uint32_t scalar,uint32_t repeat,AluminosInteractionKeyEvent);
extern "C" uint32_t aluminos_shell_v1_interaction_snapshot(uint64_t view,AluminosInteractionFrontendState*);

namespace AluminOSShell {void report_notification_counts();void poll_input_key(uint64_t view); }

// General owner-only named callback into the active realm. Same preparation,
// cleanup and status semantics as request_close; caller ends every native
// borrow/mask first, owns any payload, and supplies a static callback.
extern "C" uint32_t aluminos_shell_v1_invoke(uint64_t view,uint32_t (*invoke)(uint64_t,JS::VM&));

namespace AluminOSShell { GC::Ptr<Web::DOM::Document> active_document(u64 view); }

// Trusted application bootstrap: normal document/history lifecycle with an
// embedded HTML resource, no network fetch. Never exposed to browser script.
namespace AluminOSShell {
AluminosShellOpenResult open_document(u64 view, u32 width, u32 height, URL::URL const&, StringView html,
    InstallBindings, ViewProfile const*);
}

namespace AluminOSShell {
ViewMetadata view_metadata(u64 view);
// Admits a traversal on the frontend owner; zero delta means reload.
u32 navigate_history(u64 view, int delta);
}
