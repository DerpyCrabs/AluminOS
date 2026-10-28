#pragma once
// Linux-only log sink declaration; no native runtime emulation.
#ifdef __cplusplus
extern "C" {
#endif
void aluminos_libc_v1_LibcLog(const char*);
#ifdef __cplusplus
}
#endif
