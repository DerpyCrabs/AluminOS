//! Copy-free early validation of a trusted bootloader module; the owned token
//! survives takeover without retaining a module address or slice.
use limine::request::ModulesRequest;
#[used]
#[unsafe(link_section = ".requests")]
static MODULES: ModulesRequest = ModulesRequest::new();

/// Trust comes from the immutable harness/bootloader chain, not these bytes.
/// This private token cannot be constructed by application components.
pub struct Verified {
    #[cfg(all(target_arch="x86_64", feature="test-network"))]
    pub(crate) watchdog_seconds: Option<u16>,
    #[cfg(feature="test-network")]
    pub(crate) journal_peer: Option<aluminos_network::Endpoint>,
    #[cfg(feature="test-network")]
    pub(crate) journal_key: Option<[u8;32]>,
    #[cfg(feature="test-browser-shell")]
    pub(crate) wifi_profile: spin::Mutex<Option<aluminos_network::wifi::PersonalProfile>>,
    input_handoff: bool,
    application:crate::application::Application,
    #[cfg(feature = "test-browser")]
    resources: crate::browser_resources::Verified,
    #[cfg(feature="test-browser")]
    browser_url: crate::application::BrowserUrl,
    #[cfg(feature = "test-network")]
    https: crate::boot_https::Config,
}
pub fn capture() -> Option<Verified> {
    let modules=MODULES.response()?.modules();
    let version_two=crate::board::LAUNCH_CONTRACT.starts_with(b"AluminOS trusted launch v2\n");
    let version_three=crate::board::LAUNCH_CONTRACT.starts_with(b"AluminOS trusted launch v3\n");
    let version_four=crate::board::LAUNCH_CONTRACT.starts_with(b"AluminOS trusted launch v4\n");
    let version_five=crate::board::LAUNCH_CONTRACT.starts_with(b"AluminOS trusted launch v5\n");
    let version_six=crate::board::LAUNCH_CONTRACT.starts_with(b"AluminOS trusted launch v6\n");
    let marker=if version_six {"aluminos-launch-v6"} else if version_five {"aluminos-launch-v5"} else if version_four {"aluminos-launch-v4"} else if version_three {"aluminos-launch-v3"} else if version_two {"aluminos-launch-v2"} else {"aluminos-launch-v1"};
    let unique=|marker:&str| {
        let mut matches=modules.iter().filter(|m|m.cmdline()==marker);
        let file=matches.next()?;
        if matches.next().is_some() {return None;}
        Some(file.data())
    };
    if unique(marker)? != crate::board::LAUNCH_CONTRACT {return None;}
    #[cfg(feature="native-smp")]
    {
        let mut requests=modules.iter().filter(|m|m.cmdline()=="aluminos-nvme-write-v1");
        crate::nvme_service::capture(requests.next().map(|m|m.data()))?;
        if requests.next().is_some(){return None;}
    }
    #[cfg(all(feature="native-ext4",any(feature="test-cxx-threads",feature="test-browser")))]
    {
        let mut diagnostic=modules.iter().filter(|m|m.cmdline()=="aluminos-ext4-read-diagnostic-v1");
        crate::ext4_read_diagnostic::capture(diagnostic.next().map(|m|m.data()))?;
        if diagnostic.next().is_some(){return None;}
    }
    #[cfg(feature="test-input")]
    {
        let mut selection=modules.iter().filter(|m|m.cmdline()=="aluminos-usb-network-v1");
        crate::usb_device::capture_network_selection(selection.next().map(|m|m.data()))?;
        if selection.next().is_some(){return None;}
    }
    let mut requests=modules.iter().filter(|m|m.cmdline()=="aluminos-application-v1");
    let application=match requests.next() {
        Some(request)=>crate::application::Application::parse(request.data())?,
        None=>crate::application::Application::Browser,
    };
    if requests.next().is_some(){return None;}
    if application==crate::application::Application::IntelOffscreen && !cfg!(feature="test-vkquake"){return None;}
    if application==crate::application::Application::VkQuake && !cfg!(feature="test-vkquake"){return None;}
    #[cfg(feature="test-browser")]
    let browser_url={
        let mut urls=modules.iter().filter(|m|m.cmdline()=="aluminos-browser-url-v1");
        let value=match urls.next() {
            Some(module)=>crate::application::BrowserUrl::parse(module.data())?,
            None=>crate::application::BrowserUrl::parse(b"https://www.google.com/")?,
        };
        if urls.next().is_some(){return None;}
        value
    };


    #[cfg(feature = "test-network")]
    let https={
        if !version_three && !version_four && !version_five && !version_six {return None;}
        let firmware=crate::BOOT_DATE.response().and_then(|r|u64::try_from(r.timestamp).ok())
            .filter(|seconds|*seconds>0).map(u64::to_le_bytes);
        crate::boot_https::Config::parse(firmware.as_ref().map(|v|v.as_slice()).or_else(||unique("aluminos-time-v1"))?,
            unique("aluminos-https-root-v1")?,unique("aluminos-https-nonce-v1")?).ok()?
    };
    #[cfg(feature = "test-browser")]
    let resources = crate::browser_resources::authenticate(unique("aluminos-browser-resources-v1")?)?;
    #[cfg(feature="native-ext4")]
    crate::boot_root::capture(unique("aluminos-root-volume-v1")?)?;
    #[cfg(feature="test-network")]
    let journal_peer = {
        let mut peers = modules.iter().filter(|m| m.cmdline()=="aluminos-journal-peer-v1");
        let peer = if let Some(module) = peers.next() {
            let [a,b,c,d,hi,lo] = *<&[u8;6]>::try_from(module.data()).ok()?;
            Some(aluminos_network::Endpoint { address:[a,b,c,d], port:u16::from_be_bytes([hi,lo]) })
        } else { None };
        if peers.next().is_some() { return None; }
        peer
    };
    #[cfg(feature="test-network")]
    let journal_key = {
        let mut keys=modules.iter().filter(|m|m.cmdline()=="aluminos-journal-key-v1");
        let key=match keys.next() {Some(m)=>Some(m.data().try_into().ok()?),None=>None};
        if keys.next().is_some() {return None}
        key
    };
    #[cfg(all(target_arch="x86_64", feature="test-network"))]
    let watchdog_seconds = {
        let mut entries = modules.iter().filter(|m| m.cmdline()=="aluminos-trial-watchdog-v1");
        match entries.next() {
            Some(m) => {
                let seconds = u16::from_be_bytes(m.data().try_into().ok()?);
                if entries.next().is_some() || journal_key.is_none() || journal_peer.is_none()
                    || !(30..=600).contains(&seconds) { return None; }
                Some(seconds)
            }
            None => None,
        }
    };
    #[cfg(feature="test-browser-shell")]
    let wifi_profile = unique("aluminos-wifi-profile-v1")
        .and_then(aluminos_network::wifi::PersonalProfile::from_config)
        .and_then(|(profile, auto)| auto.then_some(profile));
    Some(Verified {
        #[cfg(feature="test-browser-shell")] wifi_profile: spin::Mutex::new(wifi_profile),
        #[cfg(all(target_arch="x86_64", feature="test-network"))] watchdog_seconds,
        #[cfg(feature="test-network")] journal_key,
        #[cfg(feature="test-network")] journal_peer,
        application,
        #[cfg(feature = "test-browser")]
        resources,
        #[cfg(feature="test-browser")]
        browser_url,
        input_handoff: (version_two || version_three || version_four || version_five || version_six) && crate::board::LAUNCH_CONTRACT
        .split(|&b|b==b'\n').any(|line|line==b"input-handoff=virtio-pci-cfg-idle-v1"),
        #[cfg(feature = "test-network")]
        https,
    })
}
impl Verified {
    pub(crate) fn intel_gpu(&self) -> Option<VerifiedIntelGpu> {
        crate::board::LAUNCH_CONTRACT.split(|&b| b == b'\n').any(|line| line == b"intel-gpu=8086:7d51-flr-v1").then_some(VerifiedIntelGpu(()))
    }
    #[cfg(feature="test-browser")]
    pub fn browser_url(&self)->&str {self.browser_url.as_str()}

    pub fn application(&self)->crate::application::Application {self.application}

    #[cfg(feature="test-nvidia")]
    pub fn nvidia_handoff(&self) -> Option<VerifiedNvidiaHandoff> {
        crate::board::LAUNCH_CONTRACT.split(|&b| b == b'\n')
            .any(|line| line == b"native-device-access=flr-memory-only")
            .then_some(VerifiedNvidiaHandoff(()))
    }
    #[cfg(feature="test-nvidia")]
    pub fn nvidia_dma(&self)->Option<VerifiedNvidiaDma> {
        crate::board::LAUNCH_CONTRACT.split(|&b|b==b'\n')
            .any(|line|line==b"native-dma=vfio-iommu-direct-coherent-v1")
            .then_some(VerifiedNvidiaDma(()))
    }
    #[cfg(feature="test-block")]
    pub fn block_handoff(&self)->Option<VerifiedBlockHandoff> {
        let lines=crate::board::LAUNCH_CONTRACT.split(|&b|b==b'\n').collect::<alloc::vec::Vec<_>>();
        [b"block-handoff=virtio-pci-cfg-ebs-reset-v1".as_slice(),
         b"block-firmware-source-sha256=08502d1e84b1d786a9e38e231c3dfd1044e48eb6c548a63eff2d7ad4cc904b06",
         b"block-qemu-reset-source-sha256=9a772b903cca961b780ca1da49a990dc6b55651900606b5a7abf7fb6ba1ecc9a"]
         .iter().all(|required|lines.contains(required)).then_some(VerifiedBlockHandoff(()))
    }
    #[cfg(feature="test-audio")]
    pub fn sound_handoff(&self)->Option<VerifiedSoundHandoff> {
        crate::board::LAUNCH_CONTRACT.split(|&b|b==b'\n').any(|line|line==b"sound-queues=never-initialized-before-kernel").then_some(VerifiedSoundHandoff(()))
    }
    #[cfg(feature="test-gpu")]
    pub fn gpu_handoff(&self) -> Option<VerifiedGpuHandoff> {
        crate::board::LAUNCH_CONTRACT.split(|&b| b == b'\n')
            .any(|line| line == b"gpu-handoff=virtio-pci-cfg-ebs-reset-v1")
            .then_some(VerifiedGpuHandoff(()))
    }

    #[cfg(feature = "test-browser")]
    pub fn resources(&self) -> &crate::browser_resources::Verified { &self.resources }
    #[cfg(feature = "test-network")]
    pub fn network_handoff(&self)->VerifiedNetworkHandoff { VerifiedNetworkHandoff(()) }
    #[cfg(feature = "test-network")]
    pub fn https(&self)->&crate::boot_https::Config { &self.https }
    pub fn usb_handoff(&self)->Option<VerifiedUsbHandoff> {
        crate::board::LAUNCH_CONTRACT.split(|&b|b==b'\n').any(|line|line==b"usb-handoff=xhci-halt-reset-v1").then_some(VerifiedUsbHandoff(()))
    }
    pub fn input_handoff(&self)->Option<VerifiedInputHandoff> {
        self.input_handoff.then_some(VerifiedInputHandoff(()))
    }
    /// Only bootstrap calls this before admitting a device. Configuration must
    /// remain immutable; USB HID hotplug does not change the PCI DMA topology.
    pub fn platform<'a>(&self,interpreter:&'a aluminos_acpi::pci::Interpreter<'_>)->Result<crate::board::dma::Platform<'a>,crate::dma::Error> {
        // SAFETY: this token comes only from early capture of the exact trusted
        // harness declaration. The runner validates its closed device/options
        // list and executable pin before launch; PCI topology remains unchanged.
        // Board admission additionally checks actual retained firmware tables.
        unsafe {crate::board::dma::Platform::from_boot_contract(interpreter)}
    }
}

/// Sealed proof from the exact trusted launch contract and unique runtime
/// module. It admits only the fixed Intel endpoint, never an arbitrary VFIO ID.
pub(crate) struct VerifiedIntelGpu(());

/// Exact reviewed firmware input-handoff premise. No constructor is exposed;
/// minting follows early exact v2 launch validation and its reviewed premise.
pub struct VerifiedInputHandoff(());
pub struct VerifiedUsbHandoff(());

#[cfg(feature="test-nvidia")]
pub struct VerifiedNvidiaHandoff(());

/// Minted only by the separate network image after exact v3/v4/v5/v6 module validation,
/// including copied trust/time/nonce inputs. The v2 path cannot construct it.
pub struct VerifiedNetworkHandoff(());

#[cfg(feature="test-gpu")]
pub struct VerifiedGpuHandoff(());

#[cfg(feature="test-audio")]
pub struct VerifiedSoundHandoff(());

#[cfg(feature="test-block")]
pub struct VerifiedBlockHandoff(());

#[cfg(feature="test-nvidia")]
pub struct VerifiedNvidiaDma(());
