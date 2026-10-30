#pragma once
#include "Embedding.h"
extern "C" {
uint32_t aluminos_shell_v1_start_desktop(uint64_t view,const uint8_t* html,size_t length);
void aluminos_shell_v1_tick(uint64_t view);
}
