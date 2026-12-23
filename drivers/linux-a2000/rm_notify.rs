// SPDX-License-Identifier: GPL-2.0
//! R615 rpc_post_event_v17_00 and NV0005_ALLOC_PARAMETERS. A queue
//! belongs to one physical RM client. No user fd, pointer or logical
//! handle crosses into firmware, in either direction.
#![forbid(unsafe_code)]

use super::{rm_event, word, Error};
#[cfg(not(test))]
use kernel::prelude::{KVVec as List, GFP_KERNEL_ACCOUNT};
#[cfg(test)]
use std::vec::Vec as List;

const POST_EVENT: u32 = 0x1003;
const CLIENT_RM: u32 = 0x04000000;
pub(crate) const OS_EVENT: u32 = 0x79;
/// Reserved kernel-internal subdevice event handle for display hotplug (HPD).
pub(crate) const KERNEL_HPD_EVENT: u32 = 0xc1000079;
/// NV2080_NOTIFIERS_HOTPLUG (cl2080_notification.h).
pub(crate) const NOTIFIER_HOTPLUG: u32 = 1;

struct Route<T> {
    event: u32,
    source: u32,
    index: u32,
    sink: T,
}

pub(crate) struct Routes<T> {
    client: u32,
    subdevice: u32,
    last: u32,
    live: List<Route<T>>,
}

impl<T> Routes<T> {
    pub(crate) fn new(client: u32, subdevice: u32) -> Self {
        Self {
            client,
            subdevice,
            last: 0,
            live: List::new(),
        }
    }

    /// Install before GSP ALLOC, under the transport lock. The response
    /// can itself be preceded by an event. Retire on failure as on FREE:
    /// even an ambiguous transport failure burns the physical name.
    pub(crate) fn subscribe(
        &mut self,
        event: u32,
        engine: Option<u32>,
        index: u32,
        sink: T,
    ) -> Result<(u32, [u8; 24]), Error> {
        let is_kernel_hpd = event == KERNEL_HPD_EVENT
            && engine.is_none()
            && index == NOTIFIER_HOTPLUG
            && !self.live.iter().any(|r| r.event == KERNEL_HPD_EVENT);
        if !is_kernel_hpd && (event >> 24 != 0xd1 || event <= self.last) {
            return Err(Error::Sequence);
        }
        if is_kernel_hpd && self.last == u32::MAX {
            return Err(Error::Sequence);
        }
        let source = match engine {
            // The RM client validates the pinned engine class. Only
            // C7C0 object events and 9072 NOTIFY_ON_VBLANK reach GSP.
            Some(h) if h >> 24 == 0xd1 && h < event && matches!(index, 1..=4 | 9) => h,
            // cl2080_notification.h, NV2080_NOTIFIERS_MAXCOUNT
            None if index < 202 => self.subdevice,
            _ => return Err(Error::Address),
        };
        let route = Route {
            event,
            source,
            index,
            sink,
        };
        #[cfg(not(test))]
        self.live
            .push(route, GFP_KERNEL_ACCOUNT)
            .map_err(|_| Error::Bounds)?;
        #[cfg(test)]
        self.live.push(route);
        if !is_kernel_hpd {
            self.last = event;
        }
        let mut args = [0; 24];
        super::put(&mut args, 0, self.client);
        super::put(&mut args, 4, source);
        super::put(&mut args, 8, OS_EVENT);
        super::put(&mut args, 12, CLIENT_RM | index);
        Ok((source, args))
    }

    pub(crate) fn unsubscribe(&mut self, event: u32) -> bool {
        let n = self.live.len();
        self.live.retain(|route| route.event != event);
        self.live.len() != n
    }

    pub(crate) fn revoke(&mut self) {
        self.live.clear();
        // A submission already past the DRM unplug check must not install
        // a new callback after the last synchronized reader has returned.
        self.last = u32::MAX;
    }

    /// Returns true for an asynchronous POST, including a late post for
    /// an already retired handle. Never send these through reply matching.
    pub(crate) fn dispatch(
        &self,
        packet: &[u8],
        mut post: impl FnMut(&T, u32, u16),
    ) -> Result<bool, Error> {
        let Some((POST_EVENT, p)) = rm_event(packet) else {
            return Ok(false);
        };
        // eventData[] starts at byte 29. sizeof(struct) may include
        // three bytes of tail padding. Never read or export those bytes.
        if p.len() < 29 || p[28] > 1 {
            return Err(Error::Packet);
        }
        let data_len = word(p, 24) as usize;
        if !(data_len..=data_len.saturating_add(3)).contains(&(p.len() - 29)) {
            return Err(Error::Bounds);
        }
        if word(p, 0) != self.client {
            return Ok(true);
        }
        let event = word(p, 4);
        let Some(anchor) = self.live.iter().find(|r| r.event == event) else {
            return Ok(true);
        };
        let index = word(p, 8);
        if p[28] == 0 {
            // _kgspRpcPostEvent -> osNotifyEvent for NV01_EVENT_OS_EVENT.
            // A targeted post selects hEvent directly (index may be zero).
            // Neither callback data nor status is part of the Linux event.
            if index == 0 || index == anchor.index {
                post(&anchor.sink, 0, 0);
            }
        } else if index == anchor.index {
            // _kgspRpcPostEvent -> osEventNotificationWithInfo. The
            // notifier list is scoped to the live event's physical source.
            let info32 = word(p, 12);
            let info16 = u16::from_le_bytes([p[16], p[17]]);
            for route in self.live.iter() {
                if route.source == anchor.source && route.index == index {
                    post(&route.sink, info32, info16);
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{put, rm_request, PAGE, RM_HEADER};
    use super::*;

    const CLIENT: u32 = 0xc1000001;
    const SUB: u32 = 0xc1002080;
    const DISP: u32 = 0xd1000007;
    const FIRST: u32 = 0xd1000010;

    fn msg(client: u32, event: u32, index: u32, list: bool) -> [u8; PAGE] {
        let mut p = [0; 29];
        put(&mut p, 0, client);
        put(&mut p, 4, event);
        put(&mut p, 8, index);
        put(&mut p, 12, 0x11223344);
        put(&mut p, 16, 0x7766);
        put(&mut p, 20, 0xaabbccdd);
        p[28] = list.into();
        let mut b = [0; PAGE];
        rm_request(&mut b, POST_EVENT, 1, &p).unwrap();
        b
    }

    #[test]
    fn allocation_uses_only_physical_handles_and_retires_names() {
        let mut routes = Routes::new(CLIENT, SUB);
        let invalid = [
            (0xc1000001, Some(DISP), 9),
            (FIRST, Some(FIRST), 9),
            (FIRST, Some(SUB), 9),
            (FIRST, Some(DISP), 10),
            (FIRST, None, 202),
            (FIRST, None, 0x0800000c),
        ];
        for (h, src, index) in invalid {
            assert!(routes.subscribe(h, src, index, 1).is_err());
        }
        let (parent, args) = routes.subscribe(FIRST, Some(DISP), 9, 1).unwrap();
        assert_eq!(parent, DISP);
        assert_eq!(word(&args, 0), CLIENT);
        assert_eq!(word(&args, 4), DISP);
        assert_eq!(word(&args, 8), 0x79);
        assert_eq!(word(&args, 12), 9 | CLIENT_RM);
        assert_eq!(&args[16..], &[0; 8]);
        assert!(routes.subscribe(FIRST, None, 9, 2).is_err());
        assert!(routes.unsubscribe(FIRST));
        assert!(!routes.unsubscribe(FIRST));
        assert!(routes.subscribe(FIRST, Some(DISP), 9, 2).is_err());
        let (parent, args) = routes.subscribe(FIRST + 1, None, 201, 2).unwrap();
        assert_eq!((parent, word(&args, 4)), (SUB, SUB));
        routes.revoke();
        assert!(routes.live.is_empty());
        assert!(routes.subscribe(FIRST + 2, None, 1, 3).is_err());
    }

    #[test]
    fn compute_events_use_the_physical_parent_and_exact_index() {
        let mut routes = Routes::new(CLIENT, SUB);
        let compute = 0xd1000005;
        for invalid in [0, 5, 0x30000001] {
            assert!(routes.subscribe(FIRST, Some(compute), invalid, 0).is_err());
        }
        for i in 1..=4 {
            let (parent, args) = routes.subscribe(FIRST + i, Some(compute), i, i).unwrap();
            assert_eq!(parent, compute);
            assert_eq!(word(&args, 4), compute);
            assert_eq!(word(&args, 12), CLIENT_RM | i);
            assert_eq!(&args[16..], &[0; 8]);
        }
        routes
            .subscribe(FIRST + 5, Some(compute + 1), 1, 5)
            .unwrap();
        routes.subscribe(FIRST + 6, None, 1, 6).unwrap();
        let mut woke = Vec::new();
        for i in 1..=4 {
            let p = msg(CLIENT, FIRST + i, i, true);
            assert!(routes.dispatch(&p, |sink, _, _| woke.push(*sink)).unwrap());
            assert!(routes.unsubscribe(FIRST + i));
            assert!(routes.dispatch(&p, |_, _, _| panic!()).unwrap());
        }
        assert_eq!(woke, [1, 2, 3, 4]);
    }

    #[test]
    fn targeted_and_list_posts_do_not_cross_sources_or_stale_names() {
        let mut routes = Routes::new(CLIENT, SUB);
        routes.subscribe(FIRST, Some(DISP), 9, 1).unwrap();
        routes.subscribe(FIRST + 1, Some(DISP), 9, 2).unwrap();
        routes.subscribe(FIRST + 2, Some(DISP + 1), 9, 3).unwrap();
        routes.subscribe(FIRST + 3, None, 9, 4).unwrap();
        routes.subscribe(FIRST + 4, None, 10, 5).unwrap();
        let mut got = Vec::new();
        for packet in [
            msg(CLIENT + 1, FIRST, 9, true),
            msg(CLIENT, FIRST + 5, 9, true),
            msg(CLIENT, FIRST, 1, true),
            msg(CLIENT, FIRST, 10, false),
            msg(CLIENT, FIRST + 1, 0, false),
            msg(CLIENT, FIRST, 9, true),
            msg(CLIENT, FIRST + 3, 9, true),
        ] {
            assert!(routes
                .dispatch(&packet, |s, a, b| got.push((*s, a, b)))
                .unwrap());
        }
        assert_eq!(
            got,
            [
                (2, 0, 0),
                (1, 0x11223344, 0x7766),
                (2, 0x11223344, 0x7766),
                (4, 0x11223344, 0x7766),
            ]
        );
        routes.unsubscribe(FIRST);
        assert!(routes
            .dispatch(&msg(CLIENT, FIRST, 9, true), |_, _, _| panic!())
            .unwrap());
        routes.revoke();
        assert!(routes
            .dispatch(&msg(CLIENT, FIRST + 1, 9, false), |_, _, _| panic!())
            .unwrap());
    }

    #[test]
    fn truncated_post_cannot_read_the_next_slot_or_steal_an_rpc() {
        let mut routes = Routes::new(CLIENT, SUB);
        routes.subscribe(FIRST, None, 1, ()).unwrap();
        let mut packet = msg(CLIENT, FIRST, 1, true);
        let skip = |_: &(), _: u32, _: u16| panic!();
        for n in 0..RM_HEADER + 29 {
            assert_eq!(routes.dispatch(&packet[..n], skip), Ok(false));
        }
        for i in [0, 4, 12, 16, 24, 28, 32, 36] {
            packet[i] ^= 0x40;
            assert_eq!(routes.dispatch(&packet, skip), Ok(false));
            packet[i] ^= 0x40;
        }
        for n in [1, u32::MAX] {
            put(&mut packet, RM_HEADER + 24, n);
            assert_eq!(routes.dispatch(&packet, skip), Err(Error::Bounds));
        }
        put(&mut packet, RM_HEADER + 24, 0);
        packet[RM_HEADER + 28] = 2;
        assert_eq!(routes.dispatch(&packet, skip), Err(Error::Packet));
        rm_request(&mut packet, POST_EVENT, 1, &[0; 28]).unwrap();
        assert_eq!(routes.dispatch(&packet, skip), Err(Error::Packet));
        rm_request(&mut packet, 0x1004, 1, &[0; 64]).unwrap();
        assert_eq!(routes.dispatch(&packet, skip), Ok(false));
        rm_request(&mut packet, 103, 1, &[0; 32]).unwrap();
        assert_eq!(routes.dispatch(&packet, skip), Ok(false));
    }

    #[test]
    fn variable_tail_is_bounded_even_for_a_padded_record() {
        let mut routes = Routes::new(CLIENT, SUB);
        routes.subscribe(FIRST, None, 1, ()).unwrap();
        let mut b = msg(CLIENT, FIRST, 1, true);
        let mut p = [0; 40];
        p[..29].copy_from_slice(&b[RM_HEADER..RM_HEADER + 29]);
        put(&mut p, 24, 8);
        p[29..].fill(0xff);
        rm_request(&mut b, POST_EVENT, 77, &p).unwrap();
        let mut received = None;
        assert!(routes
            .dispatch(&b, |_, a, b| received = Some((a, b)))
            .unwrap());
        assert_eq!(received, Some((0x11223344, 0x7766)));
        put(&mut b, RM_HEADER + 24, 7);
        assert_eq!(routes.dispatch(&b, |_, _, _| panic!()), Err(Error::Bounds));
    }

    #[test]
    fn kernel_hpd_subscription_is_independent_of_user_handles() {
        let mut routes = Routes::new(CLIENT, SUB);
        assert!(routes.subscribe(KERNEL_HPD_EVENT, None, 2, 1).is_err());
        assert!(routes.subscribe(KERNEL_HPD_EVENT, Some(DISP), 1, 1).is_err());
        let (parent, args) = routes
            .subscribe(KERNEL_HPD_EVENT, None, NOTIFIER_HOTPLUG, 99)
            .unwrap();
        assert_eq!(parent, SUB);
        assert_eq!(word(&args, 12), CLIENT_RM | NOTIFIER_HOTPLUG);
        assert!(routes
            .subscribe(KERNEL_HPD_EVENT, None, NOTIFIER_HOTPLUG, 100)
            .is_err());
        // User handles remain unaffected by kernel HPD registration.
        routes.subscribe(FIRST, None, 9, 1).unwrap();
        let p = msg(CLIENT, KERNEL_HPD_EVENT, NOTIFIER_HOTPLUG, true);
        let mut hit = Vec::new();
        assert!(routes.dispatch(&p, |s, _, _| hit.push(*s)).unwrap());
        assert_eq!(hit, [99]);
        assert!(routes.unsubscribe(KERNEL_HPD_EVENT));
    }
}
