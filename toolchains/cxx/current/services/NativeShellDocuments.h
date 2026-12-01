// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Error.h>
#include <AK/Function.h>
#include <AK/HashMap.h>
#include <AK/ThreadID.h>
#include <LibGC/Weak.h>
#include <LibURL/URL.h>
namespace JS { class Object; class VM; }
namespace Web::DOM { class Document; }

namespace AluminOS {
// Web/OS-owner-only associations for trusted shell documents. Weak references
// do not retain navigated pages; callers must revoke before retiring an OS view.
// No GC pointer crosses to the frontend or compositor owners.
class NativeShellDocuments {
public:
    static NativeShellDocuments& current();
    ~NativeShellDocuments();
    ErrorOr<void> bind(u64 view, JS::Object& global, URL::URL const& authorized_url = URL::about_srcdoc());
    GC::Ptr<Web::DOM::Document> document(u64 view);
    ErrorOr<u32> invoke(u64 view, Function<u32(u64, JS::VM&)> const& callback);
    bool is_trusted_shell(Web::DOM::Document const&) const;
    void revoke(u64 view);
    void clear();
private:
    AK::ThreadID m_owner { AK::ThreadID::current() };
    struct Grant {
        GC::Weak<Web::DOM::Document> document;
        URL::URL url;
    };
    HashMap<u64, Grant> m_documents;
};
}
