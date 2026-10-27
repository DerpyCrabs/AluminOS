#pragma once
#include <AluminOSBrowser/CloneCodec/Forward.h>
#include <AluminOSBrowser/NativePort.h>
namespace CloneCodec {
// Only the web structured-clone record uses bytes. Native service calls do not.
// Transferable ports are move-owned in-memory state, never descriptors or IDs.
class MessageBuffer {
public:
    MessageDataType const& data() const { return m_data; }
    MessageDataType take_data() { return move(m_data); }
    ErrorOr<void> extend_data_capacity(size_t n) { return m_data.try_ensure_capacity(n); }
    ErrorOr<void> append_data(u8 const* p, size_t n) { return m_data.try_append(p,n); }
    ErrorOr<void> extend(MessageBuffer&& other)
    {
        // Stream transfers concatenate holders. Transferable endpoints follow
        // the same order in an owned side list, with no byte-offset/ID rebasing.
        TRY(m_data.try_extend(other.m_data));
        ports.extend(move(other.ports));
        return {};
    }
    Vector<NonnullRefPtr<Web::HTML::NativeMessagePortState>> ports;
private:
    MessageDataType m_data;
};
}
