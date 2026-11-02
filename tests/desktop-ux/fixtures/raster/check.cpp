#include <cassert>
#include <cstdint>
extern "C" void raster_copy(unsigned char*, unsigned char const*);
int main()
{
    uint32_t state = 0x12345678;
    unsigned char source[48], output[48];
    for (unsigned round = 0; round < 1024; ++round) {
        for (auto& byte : source) { state = state * 1664525 + 1013904223; byte = state >> 24; }
        for (unsigned from = 0; from < 16; ++from) {
            for (unsigned to = 0; to < 16; ++to) {
                for (auto& byte : output) byte = 0xa5;
                raster_copy(output + to, source + from);
                for (unsigned i = 0; i < 48; ++i)
                    assert(output[i] == (i >= to && i < to + 16 ? source[from + i - to] : 0xa5));
            }
        }
    }
}
