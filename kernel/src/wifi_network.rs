//! Publish the associated radio to the network worker using owned Ethernet frames.
use alloc::sync::{Arc, Weak};
use aluminos_net::MacAddress;
use aluminos_usb::ethernet::channel::{self, Client, Notify, Owner};
use crate::browser_http::Channel;

#[derive(Clone, Copy)]
struct TxStats {
    packets: u64,
    failures: u64,
    retries: u64,
    airtime_us: u64,
    last_rate: Option<u32>,
    last_failure: Option<u8>,
}
static TX: spin::Mutex<TxStats> = spin::Mutex::new(TxStats {
    packets: 0, failures: 0, retries: 0, airtime_us: 0, last_rate: None, last_failure: None,
});
pub(crate) fn observe_tx(report: aluminos_iwlwifi::context::TxReport) {
    let mut stats = TX.lock();
    stats.packets += 1;
    stats.retries += u64::from(report.retries);
    stats.airtime_us += u64::from(report.airtime_us);
    if matches!(report.status, 1 | 2) {
        stats.last_rate = Some(report.rate_flags);
    } else {
        stats.failures += 1;
        stats.last_failure = Some(report.status);
    }
}
pub(crate) fn describe_tx(out: &mut alloc::string::String) {
    use core::fmt::Write;
    let stats = *TX.lock();
    if stats.packets != 0 {
        let _ = writeln!(out, "wifi tx-completed={} failed={} retries={} airtime-us={} last-rate-flags={:x?} last-failure={:x?}",
            stats.packets, stats.failures, stats.retries, stats.airtime_us, stats.last_rate, stats.last_failure);
    }
}

type Handoff = (Client, Option<alloc::boxed::Box<aluminos_network::Network>>);
static CLIENT: spin::Mutex<Option<Handoff>> = spin::Mutex::new(None);
static WORKER: spin::Mutex<Option<Weak<Channel>>> = spin::Mutex::new(None);

static PENDING: aluminos_usb::ethernet::deferred::Deferred = aluminos_usb::ethernet::deferred::Deferred::new();
struct Direct;
impl Notify for Direct {
    fn request(&self) {
        // During boot the caller polls the AX211 directly. SMP notification
        // becomes necessary once the network worker has subscribed.
        if WORKER.lock().as_ref().is_some_and(|w|w.strong_count()!=0) {
            crate::browser_smp::notify_home(0);
        }
    }
    fn completion(&self) {
        let worker = WORKER.lock().as_ref().and_then(Weak::upgrade);
        if let Some(worker) = worker { worker.irq_wake(); }
    }
}
pub(crate) fn flush() { if !crate::native_operation::active() { PENDING.flush(&Direct); } }
struct Wake;
impl Notify for Wake {
    fn request(&self) { PENDING.request(); flush(); }
    fn completion(&self) { PENDING.completion(); flush(); }
}
pub(crate) fn publish(mac: [u8; 6]) -> Owner {
    let (owner, client) = channel::pair(MacAddress(mac), Arc::new(Wake));
    let old = CLIENT.lock().replace((client,None));
    drop(old);
    Wake.completion();
    owner
}
pub(crate) fn subscribe(worker: &Arc<Channel>) { *WORKER.lock() = Some(Arc::downgrade(worker)); }
pub(crate) fn claim() -> Option<Handoff> { CLIENT.lock().take() }

#[cfg(all(target_arch="x86_64",feature="test-input"))]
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
        CLIENT.lock().get_or_insert((client,Some(alloc::boxed::Box::new(network))));
    } else if let Some(client)=available {
        CLIENT.lock().get_or_insert((client,None));
    } else if radio.association.is_none() {
        if let Some(profile)=radio.profile.take() {crate::shell_native::autoconnect(profile);}
    }
    result.map(|outcome|outcome.is_some_and(|(_,reboot)|reboot))
}
