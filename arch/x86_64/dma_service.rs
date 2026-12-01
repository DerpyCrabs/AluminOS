// Included in the native kernel owner to retain private capability fields.
impl Domain<'_, '_> {
    pub fn requester(&self) -> aluminos_pci::Address {
        self.device.address()
    }
}
