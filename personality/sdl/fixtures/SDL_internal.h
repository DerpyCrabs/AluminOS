/* SPDX-License-Identifier: MIT
 * Minimal SDL callback ABI for exercising the native backend without devices.
 * Production compilation separately uses the real pinned SDL headers. */
#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
typedef uint8_t Uint8;
typedef uint64_t Uint64;
typedef int16_t Sint16;
typedef struct { int value; } SDL_AtomicInt;
typedef struct SDL_Thread SDL_Thread;
#define SDLCALL
SDL_Thread *SDL_CreateThread(int (*)(void *), const char *, void *);
void SDL_WaitThread(SDL_Thread *, int *);
static inline int SDL_GetAtomicInt(SDL_AtomicInt *a) { return a->value; }
#define SDL_calloc calloc
#define SDL_free free
#define SDL_AUDIO_S16 0x8010
#define SDL_LOG_CATEGORY_AUDIO 4
bool SDL_SetError(const char *format, ...);
void SDL_LogError(int category, const char *format, ...);
Uint64 SDL_GetTicksNS(void);
void SDL_DelayNS(Uint64 ns);
