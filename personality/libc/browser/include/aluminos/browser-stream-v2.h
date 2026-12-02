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
/* Inputs are borrowed until return. Zero is an admission failure. Events
 * borrow payloads for the callback and are delivered on the browser owner. */
typedef struct {
    AluminosBrowserBytes url, origin;
    const AluminosBrowserBytes *protocols;
    size_t protocol_count;
    const AluminosBrowserBytes *extensions;
    size_t extension_count;
    const AluminosBrowserHeader *headers;
    size_t header_count;
    AluminosBrowserBytes proxy_host;
    uint16_t proxy_port;
    uint8_t include_credentials;
} AluminosBrowserWebSocket;
uint64_t aluminos_browser_v2_ws_connect(AluminosBrowserWebSocket);
enum { ALUMINOS_WS_DECIDE, ALUMINOS_WS_SEND, ALUMINOS_WS_CLOSE, ALUMINOS_WS_CANCEL };
uint32_t aluminos_browser_v2_ws_control(uint64_t id, uint32_t operation, uint16_t argument, AluminosBrowserBytes data);
enum { ALUMINOS_WS_CONNECTED, ALUMINOS_WS_MESSAGE, ALUMINOS_WS_ERROR, ALUMINOS_WS_CLOSED };
void aluminos_browser_v2_ws_destination(uint64_t id, const AluminosBrowserBytes *, size_t, const uint8_t *, size_t);
void aluminos_browser_v2_ws_event(uint64_t id, uint32_t kind, uint16_t code, uint8_t flag, AluminosBrowserBytes data);
#ifdef __cplusplus
}
#endif
#endif
