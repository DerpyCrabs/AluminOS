# Native PCM contract

The native trait is independent of Linux/ALSA and uses typed direct calls.
Fixed initial format: signed 16-bit interleaved stereo, 48000Hz, 480-frame periods.
A period borrow ends on completed submission. This is DMA buffer retirement,
not an assertion that a physical speaker has played it. The output remains
exclusively owned from begin to end. Mixing, arbitrary rate conversion, output
routing and device discovery policy belong to future native service composition.
