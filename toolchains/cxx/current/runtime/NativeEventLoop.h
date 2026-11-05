// SPDX-License-Identifier: MIT
#pragma once
namespace Core { class EventLoopManager; }
// Install before component threads start, or delegate non-browser owners from
// the embedding's manager. Uses AluminOS native monotonic waits and thread TLS.
Core::EventLoopManager& native_thread_loop_manager();
