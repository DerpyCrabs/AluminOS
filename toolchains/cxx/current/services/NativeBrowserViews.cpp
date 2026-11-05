// SPDX-License-Identifier: MIT
#include "NativeBrowserViews.h"
namespace AluminOS {
NativeBrowserViews::~NativeBrowserViews() { clear(); }
ErrorOr<NativeBrowserView*> NativeBrowserViews::create(u64 id, Web::DevicePixelSize size)
{
    VERIFY(m_owner.is_current_thread());
    if (!id || id <= m_last_id || size.is_empty()) return Error::from_errno(EINVAL);
    // Consume the identity before construction can start any component work.
    m_last_id = id;
    auto view = make<NativeBrowserView>(id,size);
    auto& result = *view;
    m_views.set(id, move(view));
    return &result;
}
NativeBrowserView* NativeBrowserViews::find(u64 id)
{
    VERIFY(m_owner.is_current_thread());
    auto entry = m_views.find(id);
    return entry == m_views.end() ? nullptr : entry->value.ptr();
}
bool NativeBrowserViews::close(u64 id)
{
    VERIFY(m_owner.is_current_thread());
    // Remove before destroying: callbacks cannot rediscover a retiring view.
    auto removed = m_views.take(id);
    return removed.has_value();
}
void NativeBrowserViews::clear()
{
    VERIFY(m_owner.is_current_thread());
    auto removed = move(m_views);
    m_views = {};
}
}
