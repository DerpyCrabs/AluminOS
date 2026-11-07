/* SPDX-License-Identifier: MIT */
#include "SDL_internal.h"
#include "../SDL_sysaudio.h"
#include "NativeAudioApi.h"
#include <stdlib.h>

/* The current HDA worker ABI accepts stereo S16/48kHz periods of 1024 frames.
 * SDL converts application streams to this device format before PlayDevice.
 * All stream authority stays on SDL's audio thread, including close. */
enum { NATIVE_FRAMES = 1024, NATIVE_SAMPLES = 2 * NATIVE_FRAMES };
struct SDL_PrivateAudioData {
    SDL_Thread *thread;
    uint64_t token;
    bool failed;
    Sint16 samples[NATIVE_SAMPLES];
};
extern int aluminos_thread_v1_creation_home(size_t, size_t *);
static int SDLCALL NativeThread(void *argument);

static bool NativeOpen(SDL_AudioDevice *device)
{
    if (device->recording) {
        return SDL_SetError("AluminOS audio capture is unavailable");
    }
    device->hidden = SDL_calloc(1, sizeof(*device->hidden));
    if (!device->hidden) {
        return false;
    }
    device->spec.format = SDL_AUDIO_S16;
    device->spec.freq = 48000;
    device->spec.channels = 2;
    device->sample_frames = NATIVE_FRAMES;
    SDL_UpdatedAudioDeviceFormat(device);
    int32_t home = aluminos_hda_v1_home();
    size_t previous;
    if (home < 0 || aluminos_thread_v1_creation_home((size_t)home, &previous)) {
        return SDL_SetError("AluminOS audio device placement unavailable");
    }
    device->hidden->thread = SDL_CreateThread(NativeThread, "AluminOS audio", device);
    size_t ignored;
    if (aluminos_thread_v1_creation_home(previous, &ignored)) abort();
    if (!device->hidden->thread) return false;
    return true;
}

static void NativeThreadInit(SDL_AudioDevice *device)
{
    struct SDL_PrivateAudioData *state = device->hidden;
    state->token = aluminos_hda_v1_open();
    if (!state->token || aluminos_hda_v1_begin(state->token) != 0) {
        state->failed = true;
        return;
    }
    AluminOSAudioClock clock = aluminos_hda_v1_clock(state->token);
    state->failed = clock.status != 0 || clock.period_frames != NATIVE_FRAMES;
}

static bool NativeWait(SDL_AudioDevice *device)
{
    struct SDL_PrivateAudioData *state = device->hidden;
    if (state->failed) {
        return false;
    }
    const Uint64 deadline = SDL_GetTicksNS() + 1000000000;
    while (!SDL_GetAtomicInt(&device->shutdown)) {
        AluminOSAudioClock clock = aluminos_hda_v1_clock(state->token);
        if (clock.status != 0 || clock.period_frames != NATIVE_FRAMES) {
            state->failed = true;
            return false;
        }
        if (clock.writable) {
            return true;
        }
        if (SDL_GetTicksNS() >= deadline) {
            state->failed = true;
            return SDL_SetError("AluminOS audio device stopped making progress");
        }
        /* Yield the worker, never spin or block the renderer. The device clock
         * gates submission; this delay does not synthesize playback progress. */
        SDL_DelayNS(1000000);
    }
    return true;
}

static Uint8 *NativeBuffer(SDL_AudioDevice *device, int *size)
{
    if (device->hidden->failed) {
        return NULL;
    }
    *size = sizeof(device->hidden->samples);
    return (Uint8 *)device->hidden->samples;
}

static bool NativePlay(SDL_AudioDevice *device, const Uint8 *buffer, int size)
{
    struct SDL_PrivateAudioData *state = device->hidden;
    if (state->failed || buffer != (const Uint8 *)state->samples ||
        size != sizeof(state->samples)) {
        return false;
    }
    /* Exactly one owner writes this device. After WaitDevice reports writable,
     * no other writer can consume its slot. A rejected period is a real error;
     * never drop it and claim successful playback. */
    if (aluminos_hda_v1_submit(state->token, state->samples, NATIVE_SAMPLES) != 0) {
        state->failed = true;
        return SDL_SetError("AluminOS audio period submission failed");
    }
    return true;
}

static void NativeThreadDeinit(SDL_AudioDevice *device)
{
    struct SDL_PrivateAudioData *state = device->hidden;
    if (state->token) {
        if (aluminos_hda_v1_close(state->token) != 0) {
            state->failed = true;
            SDL_LogError(SDL_LOG_CATEGORY_AUDIO, "AluminOS audio stream retirement failed");
        } else {
            state->token = 0;
        }
    }
}

static void NativeClose(SDL_AudioDevice *device)
{
    /* SDL has published shutdown and released its device mutex. Join our own
     * callback thread before freeing its state, including failed-open cleanup. */
    if (device->hidden && device->hidden->thread) SDL_WaitThread(device->hidden->thread, NULL);
    SDL_free(device->hidden);
    device->hidden = NULL;
}

static int SDLCALL NativeThread(void *argument)
{
    SDL_AudioDevice *device = argument;
    SDL_PlaybackAudioThreadSetup(device);
    /* SDL's normal mixer and lifecycle stay authoritative. OpenDevice holds
     * the device lock until core scratch buffers are ready; Iterate takes it.
     * Use the current WaitDevice because SDL replaces it on disconnection. */
    /* HDA starts with a fully primed ring. Its first writable period appears
     * only after that period has left the link, just like every later refill.
     * SDL's first Iterate calls PlayDevice without an implicit WaitDevice. */
    if (!device->WaitDevice(device)) SDL_AudioDeviceDisconnected(device);
    while (SDL_PlaybackAudioThreadIterate(device)) {
        if (!device->WaitDevice(device)) SDL_AudioDeviceDisconnected(device);
    }
    SDL_PlaybackAudioThreadShutdown(device);
    return 0;
}

static bool NativeInit(SDL_AudioDriverImpl *impl)
{
    impl->OpenDevice = NativeOpen;
    impl->CloseDevice = NativeClose;
    impl->ThreadInit = NativeThreadInit;
    impl->ThreadDeinit = NativeThreadDeinit;
    impl->WaitDevice = NativeWait;
    impl->GetDeviceBuf = NativeBuffer;
    impl->PlayDevice = NativePlay;
    impl->OnlyHasDefaultPlaybackDevice = true;
    impl->ProvidesOwnCallbackThread = true;
    return true;
}

AudioBootStrap ALUMINOSAUDIO_bootstrap = {
    "aluminos", "AluminOS native audio", NativeInit, false, false
};
