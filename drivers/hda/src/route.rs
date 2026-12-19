//! Discovered direct analog and digital pin/converter routes.
use crate::{
    codec::{Verbs, Widget, query},
    controller::Fault,
    hda_ffi as ffi,
};

#[derive(Clone, Copy, Debug)]
pub struct Route(ffi::HdaRoute);

impl Route {
    pub fn discover(bus: &mut impl Verbs, pin: Widget, converter: Widget) -> Result<Self, Fault> {
        Self::discover_via(bus, pin, None, converter)
    }
    pub fn discover_via(
        bus: &mut impl Verbs,
        pin: Widget,
        via: Option<Widget>,
        converter: Widget,
    ) -> Result<Self, Fault> {
        let mut path = ffi::HdaPath {
            pin: pin.into(),
            dac: converter.into(),
            via: via.map(Into::into).unwrap_or_default(),
            has_via: via.is_some(),
            phase: 0,
            list: Default::default(),
            route: Default::default(),
        };
        query(bus, |reply| ffi::hda_route(&mut path, reply))?;
        Ok(Self(path.route))
    }
    /// Caller has powered the function group and both widgets to D0.
    pub fn configure(self, bus: &mut impl Verbs, tag: u8, packet: &[u8]) -> Result<(), Fault> {
        let mut program = ffi::HdaProgram {
            tag,
            ..Default::default()
        };
        // Preserve the full length so oversized digital packets are rejected.
        program.packet.len = packet.len();
        let n = packet.len().min(program.packet.data.len());
        program.packet.data[..n].copy_from_slice(&packet[..n]);
        query(bus, |reply| ffi::hda_program(&mut program, self.0, reply))
    }
    pub fn disable(self, bus: &mut impl Verbs) -> Result<(), Fault> {
        let mut program = ffi::HdaProgram {
            disable: true,
            ..Default::default()
        };
        query(bus, |reply| ffi::hda_program(&mut program, self.0, reply))
    }
}
/// CEA stereo Audio InfoFrame. Refer sample frequency/width to the PCM stream.
pub fn hdmi_stereo_packet() -> [u8; 14] {
    ffi::hda_stereo().data[..14].try_into().unwrap()
}
