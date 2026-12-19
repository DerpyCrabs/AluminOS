// SPDX-License-Identifier: MIT
#pragma once
#include <new>
#include <stddef.h>

namespace AluminOS {
// A pool can outlive its thread: live chunks contain pointers to its buckets.
// Keep pool addresses stable and lend inactive pools to later threads. Remote
// frees still use frg's atomic pending lists, including while a pool is idle.
// Backing is retained at the peak number of simultaneous allocator owners.
template<typename Pool, typename Lock, typename Backing>
class AllocatorPools {
public:
    struct Owner {
        Owner* next;
        bool active { true };
        Pool pool;
        template<typename Domain> Owner(Owner* next, Domain* domain) : next(next), pool(domain) { }
    };
    template<typename Domain> Owner* acquire(Domain* domain)
    {
        Guard guard(m_lock);
        for (auto* owner = m_owners; owner; owner = owner->next) {
            if (!owner->active) {
                owner->active = true;
                return owner;
            }
        }
        auto* storage = Backing::allocate(sizeof(Owner));
        if (!storage) return nullptr;
        auto* owner = new (storage) Owner(m_owners, domain);
        m_owners = owner;
        return owner;
    }
    void release(Owner*& owner)
    {
        if (!owner) return;
        Guard guard(m_lock);
        owner->active = false;
        owner = nullptr;
    }
private:
    struct Guard {
        explicit Guard(Lock& lock) : lock(lock) { lock.lock(); }
        ~Guard() { lock.unlock(); }
        Lock& lock;
    };
    Lock m_lock {};
    Owner* m_owners { nullptr };
};
}
