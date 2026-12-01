// Included in the native kernel owner to retain private capability fields.
/// Retains the actual admitted requester and board/firmware proof. No
/// caller-provided address, DeviceID, or copied PendingDomain can mint this.
pub(crate) struct ItsSource {
    domain: &'static Domain<'static, 'static>,
    address: u64,
    device_id: u32,
}
impl ItsSource {
    pub(crate) fn check(&self, host: &crate::acpi_host::BootstrapHost) -> Result<(), Error> {
        self.domain.check_service_source(host)
    }
    pub(crate) fn address(&self) -> u64 { self.address }
    pub(crate) fn device_id(&self) -> u32 { self.device_id }
}
impl <'d, 'h> Domain<'d, 'h> {
    pub(crate) fn its_source(&'static self) -> Result<ItsSource, Error>
        where 'd: 'static, 'h: 'static {
        let dma::Topology::ItsOnly(route) = self.pending.topology else {
            return Err(Error::Platform);
        };
        Ok(ItsSource { domain: self,
            address: self.platform.as_ref().ok_or(Error::Platform)?.its_address(route.its_identifier)?,
            device_id: route.device_id })
    }
}
