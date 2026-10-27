#pragma once
#include <AK/OwnPtr.h>
#include <AK/Queue.h>
#include <AK/RefCounted.h>
#include <AK/RefPtr.h>
#include <AK/Weakable.h>
#include <AK/WeakPtr.h>
#include <LibGC/Weak.h>
#include <LibWeb/Forward.h>
namespace Web::HTML {
struct SerializedTransferRecord;
// Owner-thread-only, move-owned endpoint state survives MessagePort transfer.
// Peer is weak; pending records own their transferred values. No socket/FD/wire.
class NativeMessagePortState final : public RefCounted<NativeMessagePortState>, public Weakable<NativeMessagePortState> {
public:
    NativeMessagePortState();
    ~NativeMessagePortState();
    WeakPtr<NativeMessagePortState> peer;
    GC::Weak<MessagePort> owner;
    Queue<NonnullOwnPtr<SerializedTransferRecord>> pending;
    bool scheduled { false };
};
}
