#pragma once
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#define ALUMINOS_NOEXCEPT noexcept
#else
#define ALUMINOS_NOEXCEPT
#endif
void *aluminos_personality_path_allocate(size_t bytes) ALUMINOS_NOEXCEPT;
void aluminos_personality_path_free(void *pointer) ALUMINOS_NOEXCEPT;
#ifdef __cplusplus
}
#endif
#undef ALUMINOS_NOEXCEPT
