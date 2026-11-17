// SPDX-License-Identifier: MIT
#include "NativeAudioDrain.h"
#include <assert.h>
#include <deque>
#include <stdint.h>

// Model the emulated device's accepted-but-not-played FIFO. Stopping discards
// its remaining frames. Exercise every possible occupancy at the last receipt.
int main()
{
    using AluminOS::native_audio_drain_complete;
    for (unsigned occupancy = 0; occupancy <= 1536; ++occupancy) {
        std::deque<bool> fifo(occupancy, true);
        unsigned played = 24000 - occupancy;
        uint64_t completed = 24000;
        while (!native_audio_drain_complete(completed, 24000, 1536)) {
            for (unsigned frame = 0; frame < 480; ++frame) {
                if (fifo.size() == 1536) {
                    played += fifo.front();
                    fifo.pop_front();
                }
                fifo.push_back(false);
            }
            completed += 480;
        }
        assert(played == 24000); // Safe even if stop drops every queued silence.
        assert(completed == 25920);
    }
    assert(native_audio_drain_complete(0, 0, 1536)); // No audio: no padding.
    assert(native_audio_drain_complete(24000, 24000, 0)); // Link clock.
    assert(!native_audio_drain_complete(23999, 24000, 0));
    assert(!native_audio_drain_complete(UINT64_MAX, UINT64_MAX - 100, 1536));
    assert(native_audio_drain_complete(UINT64_MAX, UINT64_MAX - 1536, 1536));
    assert(!AluminOS::native_audio_drain_ready(25920,26400,24000,1536,true));
    assert(AluminOS::native_audio_drain_ready(26400,26400,24000,1536,true));
    assert(AluminOS::native_audio_drain_ready(24000,26400,24000,0,false));
    // Start drain with three outstanding periods. Admit only the finite tail,
    // retire each accepted period, and stop without discarding any receipt.
    uint64_t submitted=24000,completed=22560;
    unsigned iterations=0;
    while(!AluminOS::native_audio_drain_ready(completed,submitted,24000,1536,true)) {
        assert(++iterations<20);
        if(submitted-completed<1440 && !native_audio_drain_complete(submitted,24000,1536))submitted+=480;
        else {assert(completed<submitted);completed+=480;}
    }
    assert(submitted==25920 && completed==submitted);
}
