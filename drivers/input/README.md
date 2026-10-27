# Native input events

`no_std`, no allocator, no kernel dependency, no device numeric codes. InputSource
is polled with a finite device-event budget and an InputSink receives complete
updates. The virtio implementation is in the sibling `aluminos-virtio` crate.

Keys use semantic enums or physical unshifted US labels. They are not characters
to insert: modifiers, layouts, composition, focus and repeat policy belong to the
consumer. Repeat and release are distinct. Absolute axes use normalized 0..65535
coordinates; consumers scale those to their own content extent.

Resynchronize means input state was lost. Clear held keys/buttons, invalidate any
partial pointer state and await new observations; do not turn it into fabricated
hardware release events. Capabilities describe this source, not a global seat.
LED output returns Unsupported when the device does not advertise that LED.
