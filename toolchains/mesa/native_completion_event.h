/* SPDX-License-Identifier: MIT */
#pragma once
#include <stdint.h>

/* The callback table is immutable and lives at least as long as every lease.
 * The event is owned by the producer. retain/release pin it across unlocked waits.
 * snapshot returns an epoch; wait must park only while that epoch is current.
 * All callbacks run without the sync mutex. wait uses an absolute monotonic ns deadline. */
struct aluminos_nvk_completion_event {
   void (*retain)(void *);
   void (*release)(void *);
   uint64_t (*snapshot)(void *);
   void (*wait)(void *, uint64_t observed, uint64_t deadline);
   void (*notify)(void *);
};
struct aluminos_completion_event_handle {
   void *owner;
   const struct aluminos_nvk_completion_event *ops;
};
