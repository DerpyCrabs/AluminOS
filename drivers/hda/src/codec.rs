//! HDA 1.0a §7.3 codec topology. Node IDs come from enumeration, never board tables.
use crate::{
    Command,
    controller::{Controller, Fault, Transport},
    hda_ffi as ffi,
};
pub trait Verbs {
    fn execute(&mut self, command: Command) -> Result<u32, Fault>;
}
impl<T: Transport> Verbs for Controller<T> {
    fn execute(&mut self, command: Command) -> Result<u32, Fault> {
        Controller::execute(self, command)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Widget {
    pub codec: u8,
    pub group: u8,
    pub node: u8,
    pub capabilities: u32,
    pub pcm: u32,
    pub formats: u32,
    pub pin_caps: u32,
    pub configuration: u32,
}
impl From<Widget> for ffi::HdaWidget {
    fn from(w: Widget) -> Self {
        Self {
            codec: w.codec,
            group: w.group,
            node: w.node,
            capabilities: w.capabilities,
            pcm: w.pcm,
            formats: w.formats,
            pin_caps: w.pin_caps,
            configuration: w.configuration,
        }
    }
}
impl From<ffi::HdaWidget> for Widget {
    fn from(w: ffi::HdaWidget) -> Self {
        Self {
            codec: w.codec,
            group: w.group,
            node: w.node,
            capabilities: w.capabilities,
            pcm: w.pcm,
            formats: w.formats,
            pin_caps: w.pin_caps,
            configuration: w.configuration,
        }
    }
}
impl Widget {
    pub fn kind(&self) -> u8 {
        ffi::hda_kind((*self).into())
    }
    pub fn digital(&self) -> bool {
        ffi::hda_digital((*self).into())
    }
    pub fn has_connections(&self) -> bool {
        ffi::hda_connected((*self).into())
    }
}

pub(crate) fn query(
    bus: &mut impl Verbs,
    mut next: impl FnMut(u32) -> ffi::HdaQuery,
) -> Result<(), Fault> {
    let mut reply = 0;
    loop {
        let q = next(reply);
        Fault::check(q.status)?;
        match q.action {
            0 => return Ok(()),
            1 => reply = bus.execute(Command { word: q.word })?,
            _ => return Err(Fault::Failed),
        }
    }
}

/// Enumerate every audio group and widget, rejecting overlapping node ranges.
/// The visitor may collect descriptors or inspect routes; enumeration itself
/// never changes power, selection, pin state or stream routing.
pub fn discover(
    bus: &mut impl Verbs,
    codec: u8,
    mut visit: impl FnMut(Widget) -> Result<(), Fault>,
) -> Result<usize, Fault> {
    let mut scan = ffi::HdaScan {
        phase: 0,
        group: 0,
        groups_end: 0,
        node: 0,
        nodes_end: 0,
        count: 0,
        pcm: 0,
        formats: 0,
        widget: Default::default(),
        occupied: [0; 256],
    };
    let mut reply = 0;
    loop {
        let q = ffi::hda_discover(&mut scan, codec, reply);
        Fault::check(q.status)?;
        match q.action {
            0 => return Ok(usize::from(scan.count)),
            1 => reply = bus.execute(Command { word: q.word })?,
            2 => {
                visit(scan.widget.into())?;
                reply = 0;
            }
            _ => return Err(Fault::Failed),
        }
    }
}

impl Default for ffi::HdaList {
    fn default() -> Self {
        Self {
            phase: 0,
            long: false,
            count: 0,
            offset: 0,
            len: 0,
            nodes: [0; 256],
        }
    }
}

#[derive(Debug)]
pub struct Connections(ffi::HdaList);
impl Connections {
    pub fn nodes(&self) -> &[u8] {
        &self.0.nodes[..self.0.len]
    }
}

/// Expand the wire list without losing selector indices. A range includes nodes
/// after the preceding entry up to its encoded endpoint; the first entry cannot
/// be a range. Both short and long wire representations are accepted.
pub fn connections(bus: &mut impl Verbs, widget: &Widget) -> Result<Connections, Fault> {
    let mut list = ffi::HdaList::default();
    let w = (*widget).into();
    query(bus, |reply| ffi::hda_connections(&mut list, w, reply))?;
    Ok(Connections(list))
}
