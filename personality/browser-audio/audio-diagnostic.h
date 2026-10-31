#pragma once
#include <stdint.h>
// Explicit diagnostic object only. No pointer or callback crosses this entry.
namespace Audio {
extern "C" uint32_t aluminos_audio_diagnostic_control(uint32_t action);
}
