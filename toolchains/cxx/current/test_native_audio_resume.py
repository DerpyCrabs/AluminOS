"""Run native playback lease transitions and clock decisions against a host device."""
from pathlib import Path
import subprocess
import tempfile
import unittest

from test_gpu_maintenance import function


class NativeAudioResume(unittest.TestCase):
    def test_second_lease_resizes_and_drains(self):
        services = Path(__file__).resolve().parent / 'services'
        source = (services / 'NativePlaybackStream.cpp').read_text()
        methods = '\n'.join(function(source, signature) for signature in
                            ('bool open_lease()', 'bool begin()', 'bool end()'))
        # Exercise the worker's running-clock validation and drain/close branch.
        run = function(source, 'intptr_t run()')
        clock_step = run[run.index('auto clock ='):run.index('// A queued drain')]
        fixture = r'''
#include "NativeAudioApi.h"
#include "NativeAudioDrain.h"
#include <cassert>
#include <vector>
using AluminOS::native_audio_drain_ready;

struct Device {
    unsigned opens = 0, closes = 0;
    bool running = false, completion_clock = true;
    unsigned drain_padding_frames = 0;
    uint64_t played = 0, submitted = 0;
    uint64_t open() { assert(opens == closes); return ++opens; }
    AluminOSAudioClock clock(uint64_t token) {
        assert(token == opens && opens > closes);
        return {0, played, submitted, token == 1 ? 48u : 96u,
                token == 1 ? 192u : 288u, 0, running ? 0u : 1u};
    }
    unsigned set_level(uint64_t, unsigned, bool) { return 0; }
    unsigned begin(uint64_t) { running = true; played = submitted = 0; return 0; }
    unsigned close(uint64_t token) {
        assert(token == opens && opens > closes);
        running = false;
        ++closes;
        return 0;
    }
};

struct Worker {
    Device m_api;
    AluminOSAudioClock m_geometry {};
    uint64_t m_token = 0, m_last_data = 0;
    unsigned m_gain = 100, m_staged_data_frames = 0, drains = 0;
    bool m_running = false, m_playing = false, m_period_staged = false;
    std::vector<float> m_float;
    std::vector<int16_t> m_pcm;
    METHODS
    void finish_drains(bool success) { assert(success); ++drains; }
    void poll() {
        bool healthy = true;
        do {
            CLOCK_STEP
        } while (false);
        assert(healthy);
    }
};
int main() {
    Worker worker;
    for (unsigned frames : {48u, 96u}) {
        assert(worker.begin());
        assert(worker.m_float.size() == frames * 2 && worker.m_pcm.size() == frames * 2);
        worker.m_api.submitted = worker.m_last_data = frames;
        worker.poll();
        assert(worker.m_running && worker.drains == worker.m_api.opens - 1);
        worker.m_api.played = frames;
        worker.poll();
        assert(!worker.m_running && !worker.m_token && worker.drains == worker.m_api.opens);
    }
    assert(worker.m_api.closes == 2);
}
'''.replace('METHODS', methods).replace('CLOCK_STEP', clock_step)
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / 'resume'
            subprocess.run(['c++', '-std=c++20', '-Wall', '-Wextra', '-Werror',
                            '-I', str(services), '-x', 'c++', '-', '-o', str(binary)],
                           input=fixture, text=True, check=True)
            subprocess.run([binary], check=True)


if __name__ == '__main__':
    unittest.main()
