/* SPDX-License-Identifier: MIT */
#pragma once
#include "SDL_internal.h"
typedef struct SDL_AudioDevice {
    bool recording;
    struct { int format, freq, channels; } spec;
    int sample_frames, buffer_size;
    SDL_AtomicInt shutdown;
    struct SDL_PrivateAudioData *hidden;
    bool (*WaitDevice)(struct SDL_AudioDevice *);
} SDL_AudioDevice;
typedef struct {
    bool (*OpenDevice)(SDL_AudioDevice *);
    void (*CloseDevice)(SDL_AudioDevice *);
    void (*ThreadInit)(SDL_AudioDevice *);
    void (*ThreadDeinit)(SDL_AudioDevice *);
    bool (*WaitDevice)(SDL_AudioDevice *);
    Uint8 *(*GetDeviceBuf)(SDL_AudioDevice *, int *);
    bool (*PlayDevice)(SDL_AudioDevice *, const Uint8 *, int);
    bool OnlyHasDefaultPlaybackDevice;
    bool ProvidesOwnCallbackThread;
} SDL_AudioDriverImpl;
typedef struct {
    const char *name, *description;
    bool (*init)(SDL_AudioDriverImpl *);
    bool demand_only, preferred;
} AudioBootStrap;
void SDL_UpdatedAudioDeviceFormat(SDL_AudioDevice *);
void SDL_PlaybackAudioThreadSetup(SDL_AudioDevice *);
bool SDL_PlaybackAudioThreadIterate(SDL_AudioDevice *);
void SDL_PlaybackAudioThreadShutdown(SDL_AudioDevice *);
void SDL_AudioDeviceDisconnected(SDL_AudioDevice *);
