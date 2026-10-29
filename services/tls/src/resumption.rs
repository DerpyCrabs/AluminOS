//! Bounded, opportunistic TLS 1.3 tickets scoped to one authenticated config.
use alloc::{collections::VecDeque, sync::Arc};
use rustls::{client::{ClientSessionStore, Tls12ClientSessionValue, Tls13ClientSessionValue},
    pki_types::ServerName, NamedGroup};

const TICKETS: usize = 8;
struct Store {
    name: ServerName<'static>,
    tickets: spin::Mutex<VecDeque<Tls13ClientSessionValue>>,
}
impl core::fmt::Debug for Store {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("BoundedTls13Tickets") // Never format ticket secrets.
    }
}
pub(super) fn store(name: ServerName<'static>) -> Arc<dyn ClientSessionStore> {
    Arc::new(Store { name, tickets: spin::Mutex::new(VecDeque::with_capacity(TICKETS)) })
}
impl ClientSessionStore for Store {
    // The provider has one fixed group; no cross-connection hint is needed.
    fn set_kx_hint(&self, _: ServerName<'static>, _: NamedGroup) {}
    fn kx_hint(&self, _: &ServerName<'_>) -> Option<NamedGroup> { None }
    fn set_tls12_session(&self, _: ServerName<'static>, _: Tls12ClientSessionValue) {}
    fn tls12_session(&self, _: &ServerName<'_>) -> Option<Tls12ClientSessionValue> { None }
    fn remove_tls12_session(&self, _: &ServerName<'static>) {}
    fn insert_tls13_ticket(&self, name: ServerName<'static>, value: Tls13ClientSessionValue) {
        if name != self.name { return; }
        // Never spin, schedule, call foreign code or allocate while holding the
        // guard. Busy (including reentry) means a cache miss, not TLS failure.
        // Evicted secrets are dropped after releasing exclusion.
        let evicted = if let Some(mut tickets) = self.tickets.try_lock() {
            let evicted = if tickets.len() == TICKETS { tickets.pop_front() } else { None };
            tickets.push_back(value);
            evicted
        } else { return; };
        drop(evicted);
    }
    fn take_tls13_ticket(&self, name: &ServerName<'static>) -> Option<Tls13ClientSessionValue> {
        if name != &self.name { return None; }
        // Removal transfers the ticket exactly once. Rustls enforces lifetime,
        // cipher/verifier identity and Finished authentication on use.
        self.tickets.try_lock()?.pop_front()
    }
}
