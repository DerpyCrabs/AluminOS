# HDA command ownership

Original MIT implementation from Intel High Definition Audio Specification 1.0a,
sections 3.6–3.7 and 4.4:
https://www.intel.com/content/dam/www/public/us/en/documents/product-specifications/high-definition-audio-specification.pdf

This crate owns protocol state only. It grants no PCI, MMIO, DMA or interrupt
authority. A hardware adapter must retain those owners through a completed stop,
publish CORB writes before updating CORBWP, and acquire RIRB writes before reading.
Only one verb may await a response. A failed publication, timeout, controller
memory error or RIRB overrun poisons the command session; a late response cannot
be assigned to another request. New state requires a completed hardware reset.

The adapter must service responses before a full ring lap; hardware FIFO-overrun
status does not prove software kept up with the RIRB. Initial codec discovery
will disable unsolicited delivery. This crate does not yet initialize hardware,
discover widgets, program playback DMA or claim audible output.

Run `cargo test -p aluminos-hda` on Mind/Spark. Tests cover both verb formats,
one-request admission, independent unsolicited events, failure isolation and
wraparound for all three specified ring sizes. They are protocol tests, not
hardware acceptance.
