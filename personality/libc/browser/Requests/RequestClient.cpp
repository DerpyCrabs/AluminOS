#include <LibRequests/RequestClient.h>
#include <aluminos/browser-v1.h>
namespace {
HashMap<u64, RefPtr<Requests::Request>>& active() { static HashMap<u64, RefPtr<Requests::Request>> map; return map; }
u64 next_id = 1;
AluminosBrowserBytes bytes(StringView s) { return { reinterpret_cast<uint8_t const*>(s.characters_without_null_termination()), s.length() }; }
Optional<Requests::NetworkError> error_from_native(uint32_t error)
{
    using E = Requests::NetworkError;
    switch (error) {
    case ALUMINOS_BROWSER_NETWORK_OK: return {};
    case ALUMINOS_BROWSER_NETWORK_DNS: return E::UnableToResolveHost;
    case ALUMINOS_BROWSER_NETWORK_CONNECT: return E::UnableToConnect;
    case ALUMINOS_BROWSER_NETWORK_TIMEOUT: return E::TimeoutReached;
    case ALUMINOS_BROWSER_NETWORK_INCOMPLETE: return E::IncompleteContent;
    case ALUMINOS_BROWSER_NETWORK_TLS: return E::SSLHandshakeFailed;
    case ALUMINOS_BROWSER_NETWORK_CERTIFICATE: return E::SSLVerificationFailed;
    default: return E::Unknown;
    }
}
struct Start {
    bool ran { false }; u64 id; ByteString method; ByteString url; ByteBuffer body; Vector<HTTP::Header> headers; uint32_t cache_mode;
    static void run(void* value)
    {
        auto& s = *static_cast<Start*>(value); s.ran = true;
        if (!active().contains(s.id)) return; // Cancelled before dispatch.
        Vector<AluminosBrowserHeader> headers;
        for (auto const& h : s.headers) headers.append({ bytes(h.name), bytes(h.value) });
        AluminosBrowserRequest request { s.id, bytes(s.method), bytes(s.url), { s.body.data(), s.body.size() }, headers.data(), headers.size(), s.cache_mode };
        if (auto error = aluminos_browser_v1_request_start(&request)) aluminos_browser_v1_response_finish(s.id, error);
    }
    static void destroy(void* value) { auto* s = static_cast<Start*>(value); if (!s->ran) { auto request = active().get(s->id); if (request.has_value()) request.value()->stop(); } delete s; }
};
}
namespace Requests {
RequestClient::~RequestClient()
{
    aluminos_browser_v1_assert_owner_thread();
    for (auto& entry : m_requests) {
        active().remove(entry.key);
        aluminos_browser_v1_request_cancel(entry.key);
    }
}
RefPtr<Request> RequestClient::start_request(ByteString const& method, URL::URL const& url, Optional<HTTP::HeaderList const&> headers, ReadonlyBytes body, HTTP::CacheMode cache_mode, Core::ProxyData const& proxy)
{
    aluminos_browser_v1_assert_owner_thread();
    if (proxy.type != Core::ProxyData::Direct) return nullptr; // Unsupported proxy, never silently bypass it.
    VERIFY(next_id != 0); auto id = next_id++;
    auto request = adopt_ref(*new Request(*this, id));
    m_requests.set(id, request); active().set(id, request);
    auto* start = new Start { false, id, method, url.serialize().to_byte_string(), MUST(ByteBuffer::copy(body)), headers.has_value() ? headers->headers() : Vector<HTTP::Header> {}, static_cast<uint32_t>(cache_mode) };
    aluminos_browser_v1_enqueue({ start, Start::run, Start::destroy });
    return request;
}
bool RequestClient::stop_request(Request& request)
{
    bool was_active = active().remove(request.id());
    m_requests.remove(request.id());
    if (was_active) aluminos_browser_v1_request_cancel(request.id());
    return was_active;
}
void RequestClient::ensure_connection(URL::URL const&, RequestServer::CacheLevel)
{
    // A preconnect is only a performance hint. Real connection starts with request_start.
}
}
extern "C" void aluminos_browser_v1_response_headers(uint64_t id, uint32_t status, const AluminosBrowserHeader* fields, size_t count)
{
    aluminos_browser_v1_assert_owner_thread();
    auto entry = active().get(id); if (!entry.has_value()) return;
    auto request = entry.value(); auto headers = HTTP::HeaderList::create();
    for (size_t i=0; i<count; ++i) headers->append({ ByteString(reinterpret_cast<char const*>(fields[i].name.data), fields[i].name.size), ByteString(reinterpret_cast<char const*>(fields[i].value.data), fields[i].value.size) });
    request->receive_headers(move(headers), status);
}
extern "C" void aluminos_browser_v1_response_chunk(uint64_t id, AluminosBrowserBytes data)
{
    aluminos_browser_v1_assert_owner_thread();
    auto entry = active().get(id); if (!entry.has_value()) return;
    auto request = entry.value(); request->receive_chunk({ data.data, data.size });
}
extern "C" void aluminos_browser_v1_response_finish(uint64_t id, uint32_t error)
{
    aluminos_browser_v1_assert_owner_thread();
    auto entry = active().get(id); if (!entry.has_value()) return;
    auto request = entry.value(); active().remove(id);
    request->finish(error_from_native(error));
}
