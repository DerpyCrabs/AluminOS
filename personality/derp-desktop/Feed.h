#pragma once
#include <AK/Types.h>
#include <stddef.h>
namespace AluminOSDerp {
// Synchronous language-boundary borrows only. Events are typed owned values on
// the Rust side; no JSON, URL commands or native byte transport is used.
struct FeedBytes { uint8_t const* data;size_t size; };
struct FeedEvent {FeedBytes type,path,old_path,new_path;uint32_t present;};
struct FeedResult {uint32_t status,accepted;uint64_t channel,epoch;};
static_assert(sizeof(FeedEvent)==72 && sizeof(FeedResult)==24);
}
extern "C" {
AluminOSDerp::FeedResult aluminos_derp_v1_feed_subscribe(uint64_t,uint64_t);
AluminOSDerp::FeedResult aluminos_derp_v1_feed_unsubscribe(uint64_t,uint64_t,uint64_t);
AluminOSDerp::FeedResult aluminos_derp_v1_feed_online(uint64_t,uint64_t,uint32_t);
AluminOSDerp::FeedResult aluminos_derp_v1_feed_disconnected(uint64_t,uint64_t,uint64_t);
AluminOSDerp::FeedResult aluminos_derp_v1_feed_resync(uint64_t,uint64_t,uint64_t);
AluminOSDerp::FeedResult aluminos_derp_v1_feed_drain(uint64_t,uint64_t,uint64_t);
AluminOSDerp::FeedResult aluminos_derp_v1_feed_publish(uint64_t,uint64_t,uint64_t,AluminOSDerp::FeedEvent);
void aluminos_derp_v1_feed_request_started(uint64_t,uint64_t);
void aluminos_derp_v1_feed_request_finished(uint64_t,uint64_t);
uint32_t aluminos_derp_v1_feed_deliver(uint64_t,uint64_t,uint64_t,uint32_t,AluminOSDerp::FeedEvent,void (*)(uint64_t,uint32_t),uint64_t);
void aluminos_derp_v1_feed_cancel(uint64_t);
}
