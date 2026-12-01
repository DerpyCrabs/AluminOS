// SPDX-License-Identifier: MIT
#ifndef ALUMINOS_BROWSER_STREAM_V2_H
#define ALUMINOS_BROWSER_STREAM_V2_H
#include <aluminos/browser-v1.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Streaming opt-in: accepted requests initially pause response/TLS reads.
 * Resume with response_pause(id,0) after installing consumer capacity. A pause
 * permits an already decoded callback batch to finish, but no subsequent batch
 * is read until every previous callback retires AND the consumer has resumed.
 * Return 7 before admission on unsupported backends; 6 for a retired identity.
 * No shared TLS session tickets: this ABI does not carry a site-partition key.
 * Descriptors and callbacks otherwise follow v1 ownership/order contracts. */
uint32_t aluminos_browser_v2_request_start_streamed(const AluminosBrowserRequest *);
uint32_t aluminos_browser_v2_request_start_http_proxy(const AluminosBrowserRequest *, AluminosBrowserBytes host, uint16_t port);
uint32_t aluminos_browser_v2_request_start_with_policy(const AluminosBrowserRequest *, AluminosBrowserBytes proxy_host, uint16_t proxy_port);
uint32_t aluminos_browser_v2_allow_destination(uint64_t);
void aluminos_browser_v2_destination(uint64_t, const AluminosBrowserBytes *aliases, size_t alias_count, const uint8_t *ipv4_octets, size_t address_count);
uint32_t aluminos_browser_v2_response_pause(uint64_t, uint32_t paused);
#ifdef __cplusplus
}
#endif
#endif
