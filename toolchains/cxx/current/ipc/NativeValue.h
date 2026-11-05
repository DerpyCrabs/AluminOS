// SPDX-License-Identifier: MIT
#pragma once
#include <AK/AtomicRefCounted.h>
#include <AK/Error.h>
#include <AK/NonnullRefPtr.h>
#include <errno.h>

namespace IPC {
template<typename T> class NativeValueOf;
// Native components share one address space. Payloads must own their data and
// permit destruction on any participating owner; this is not process isolation.
class NativeValue : public AtomicRefCounted<NativeValue> {
public:
    virtual ~NativeValue() = default;
private:
    template<typename T> friend class NativeValueOf;
    explicit NativeValue(void const* type) : m_type(type) { }
    void const* m_type;
};
template<typename T> class NativeValueOf final : public NativeValue {
public:
    static NonnullRefPtr<NativeValue> create(T value)
    {
        return adopt_ref(*new NativeValueOf(move(value)));
    }
    static ErrorOr<T> take(NonnullRefPtr<NativeValue> object)
    {
        if (object->m_type != &s_type) return Error::from_errno(EINVAL);
        return static_cast<NativeValueOf const&>(*object).m_value;
    }
private:
    explicit NativeValueOf(T value) : NativeValue(&s_type), m_value(move(value)) { }
    inline static char s_type;
    T const m_value;
};
}
