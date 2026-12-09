//! Publish the associated radio to the network worker using owned Ethernet frames.
use alloc::sync::{Arc, Weak};
use aluminos_net::MacAddress;
use aluminos_usb::ethernet::channel::{self, Client, Notify, Owner};
use crate::{browser_http::Channel, local_lock::LocalLock};

#[derive(Clone, Copy)]
struct TxStats {
    packets: u64,
    failures: u64,
    retries: u64,
    airtime_us: u64,
    last_rate: Option<u32>,
    last_failure: Option<u8>,
    rx_frames: u64,
    rx_ba_frames: u64,
    rx_amsdu: u64,
    rx_ampdu: u64,
    rx_retries: u64,
    last_rx_rate: u32,
    max_rx_rate: u32,
    last_rx_energy: (u8, u8),
    tx_amsdu: u64,
    tx_amsdu_max: u16,
    irq_count: u64,
}
static TX: LocalLock<TxStats> = LocalLock::new(TxStats {
    packets: 0, failures: 0, retries: 0, airtime_us: 0, last_rate: None, last_failure: None,
    rx_frames: 0, rx_ba_frames: 0, rx_amsdu: 0, rx_ampdu: 0, rx_retries: 0,
    last_rx_rate: 0, max_rx_rate: 0, last_rx_energy: (0, 0),
    tx_amsdu: 0, tx_amsdu_max: 0, irq_count: 0,
});
static LINK_SUMMARY: LocalLock<alloc::string::String> = LocalLock::new(alloc::string::String::new());
static IRQ_SUMMARY: LocalLock<alloc::string::String> = LocalLock::new(alloc::string::String::new());
pub(crate) fn set_link_summary(summary: alloc::string::String) {
    LINK_SUMMARY.with(|slot| *slot = summary);
}
pub(crate) fn set_irq_summary(summary: alloc::string::String) {
    IRQ_SUMMARY.with(|slot| *slot = summary);
}
pub(crate) fn observe_rx(
    frames: u64,
    ba_frames: u64,
    amsdu: u64,
    ampdu: u64,
    rx_retries: u64,
    rx_rate: u32,
    max_rx_rate: u32,
    rx_energy: (u8, u8),
) {
    TX.with(|stats| {
        stats.rx_frames += frames;
        stats.rx_ba_frames += ba_frames;
        stats.rx_amsdu += amsdu;
        stats.rx_ampdu += ampdu;
        stats.rx_retries += rx_retries;
        if rx_rate != 0 {
            stats.last_rx_rate = rx_rate;
            stats.last_rx_energy = rx_energy;
            if (max_rx_rate & 0x07ff) > (stats.max_rx_rate & 0x07ff) {
                stats.max_rx_rate = max_rx_rate;
            }
        }
    });
}
pub(crate) fn observe_tx_amsdu(count: u64, max_len: u16) {
    TX.with(|stats| {
        stats.tx_amsdu += count;
        if max_len > 0 {
            stats.tx_amsdu_max = max_len;
        }
    });
}
pub(crate) fn observe_tx(report: aluminos_iwlwifi::context::TxReport) {
    TX.with(|stats| {
        stats.packets += 1;
        stats.retries += u64::from(report.retries);
        stats.airtime_us += u64::from(report.airtime_us);
        if matches!(report.status, 1 | 2) {
            stats.last_rate = Some(report.rate_flags);
        } else {
            stats.failures += 1;
            stats.last_failure = Some(report.status);
        }
    });
}
pub(crate) fn observe_irq_count(count: u64) {
    TX.with(|stats| {
        stats.irq_count = count;
    });
}
pub(crate) fn irq_count() -> u64 {
    TX.with(|stats| stats.irq_count)
}
pub(crate) fn describe_tx(out: &mut alloc::string::String) {
    use core::fmt::Write;
    LINK_SUMMARY.with(|summary| {
        if !summary.is_empty() {
            let _ = writeln!(out, "{summary}");
        }
    });
    IRQ_SUMMARY.with(|summary| {
        if !summary.is_empty() {
            let _ = writeln!(out, "{summary}");
        }
    });
    let stats = TX.with(|stats| *stats);
    if stats.packets != 0 || stats.rx_frames != 0 {
        let _ = writeln!(
            out,
            "wifi tx-completed={} tx-amsdu={}(max={}) failed={} retries={} airtime-us={} last-rate-flags={:x?} last-failure={:x?} rx-frames={} rx-ba={} rx-amsdu={} rx-ampdu={} rx-ret={} rx-rate={:#x}(max={:#x}) rssi=({},{}) irq={}",
            stats.packets, stats.tx_amsdu, stats.tx_amsdu_max, stats.failures, stats.retries, stats.airtime_us, stats.last_rate, stats.last_failure,
            stats.rx_frames, stats.rx_ba_frames, stats.rx_amsdu, stats.rx_ampdu, stats.rx_retries,
            stats.last_rx_rate, stats.max_rx_rate, stats.last_rx_energy.0, stats.last_rx_energy.1, stats.irq_count
        );
    }
}

type Handoff = (Client, Option<alloc::boxed::Box<aluminos_network::Network>>);
static CLIENT: LocalLock<Option<Handoff>> = LocalLock::new(None);
static WORKER: LocalLock<Option<Weak<Channel>>> = LocalLock::new(None);

static PENDING: aluminos_usb::ethernet::deferred::Deferred = aluminos_usb::ethernet::deferred::Deferred::new();
struct Direct;
impl Notify for Direct {
    fn request(&self) {
        // During boot the caller polls the AX211 directly. SMP notification
        // becomes necessary once the network worker has subscribed.
        if WORKER.with(|slot| slot.as_ref().is_some_and(|w| w.strong_count() != 0)) {
            crate::browser_smp::notify_home(0);
        }
    }
    fn completion(&self) {
        let worker = WORKER.with(|slot| slot.as_ref().and_then(Weak::upgrade));
        if let Some(worker) = worker { worker.irq_wake(); }
    }
}
pub(crate) fn flush() { if !crate::native_operation::active() { PENDING.flush(&Direct); } }
struct Wake;
impl Notify for Wake {
    fn request(&self) { PENDING.request(); flush(); }
    fn completion(&self) { PENDING.completion(); flush(); }
}
pub(crate) fn publish(mac: [u8; 6], tx_l4_csum: bool) -> Owner {
    let (owner, mut client) = channel::pair_pipelined(MacAddress(mac), Arc::new(Wake), 2048, 1024);
    if tx_l4_csum {
        client.set_checksum_offload(aluminos_net::ChecksumOffload {
            rx_ipv4: false,
            rx_tcp_udp: false,
            tx_ipv4: false,
            tx_tcp_udp: true,
        });
    }
    let old = CLIENT.with(|slot| slot.replace((client, None)));
    drop(old);
    Wake.completion();
    owner
}
pub(crate) fn subscribe(worker: &Arc<Channel>) { WORKER.with(|slot| *slot = Some(Arc::downgrade(worker))); }
pub(crate) fn claim() -> Option<Handoff> { CLIENT.with(Option::take) }

// A losing handoff may own TCP sockets and notify on drop. Retire it only
// after releasing the publication lock.
fn restore(handoff: Handoff) {
    let mut candidate = Some(handoff);
    CLIENT.with(|slot| {
        if slot.is_none() { *slot = candidate.take(); }
    });
}

pub(crate) fn early_journal(
    host: &crate::acpi_host::BootstrapHost,
    radio: &mut crate::acpi_guest::WifiBoot,
    peer: aluminos_network::Endpoint,
    key: Option<&[u8;32]>,
) -> Result<bool, aluminos_usb::Error> {
    if let Some(request)=crate::shell_native::take_wifi_request() {
        if radio.authenticate_selected(host,request.bssid).is_err() {
            crate::shell_native::autoconnect(request.profile);
            return Err(aluminos_usb::Error::Backend);
        }
        radio.profile=Some(request.profile);
    } else if radio.association.is_none() {
        return Ok(false);
    }
    let mut seed=[0;8];
    crate::arch::entropy::fill(&mut seed).map_err(|_|aluminos_usb::Error::Backend)?;
    let (mut available,mut transport)=match claim() {
        Some((client,Some(network)))=>(None,Some((client,*network))),
        Some((client,None))=>(Some(client),None),
        None=>(None,None),
    };
    let result=crate::usb_device::send_boot_journal(host,peer,key,seed,&mut transport,||{
        radio.poll_association(host).map_err(|_|aluminos_usb::Error::Backend)?;
        Ok(available.take().or_else(||claim().map(|(client,_)|client)))
    });
    if let Some((client,network))=transport {
        // The DHCP client and management listener belong to the link even
        // when the collector disconnects or the upload times out.
        restore((client, Some(alloc::boxed::Box::new(network))));
    } else if let Some(client)=available {
        restore((client, None));
    } else if radio.association.is_none() {
        if let Some(profile)=radio.profile.take() {crate::shell_native::autoconnect(profile);}
    }
    result.map(|outcome|outcome.is_some_and(|(_,reboot)|reboot))
}
