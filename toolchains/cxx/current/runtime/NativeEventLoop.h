// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Optional.h>
#include <AK/Types.h>
namespace Core { class EventLoopManager; }
// Install before component threads start, or delegate non-browser owners from
// the embedding's manager. Uses AluminOS native monotonic waits and thread TLS.
Core::EventLoopManager& native_thread_loop_manager();
// Owner-only integration with an existing native dispatcher (e.g. the GPU
// owner). Pump Core with DontWaitForEvents, then combine this absolute monotonic
// deadline with the dispatcher's own deadlines. Capture its wake epoch BEFORE
// pumping and use a predicate wait to avoid losing concurrent notifications.
// The hook runs on arbitrary producer threads, under the wake-state mutex:
// it must only notify the external dispatcher, never reenter Core or wait.
// Passing nullptr detaches; return guarantees any prior hook has finished.
void native_thread_loop_set_wake_hook(void (*)());
Optional<u64> native_thread_loop_next_deadline();
