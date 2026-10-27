#include <LibRequests/Request.h>
#include <LibRequests/RequestClient.h>
#include <aluminos/browser-v1.h>
namespace Requests {
Request::Request(RequestClient& client, u64 id) : m_client(client), m_id(id) { }
bool Request::stop()
{
    aluminos_browser_v1_assert_owner_thread();
    if (m_finished) return false;
    m_finished = true;
    m_buffered = nullptr; m_on_headers = nullptr; m_on_data = nullptr; m_on_finish = nullptr;
    on_certificate_requested = nullptr;
    m_buffer.clear();
    return m_client && m_client->stop_request(*this);
}
void Request::set_buffered_request_finished_callback(BufferedRequestFinished callback)
{
    VERIFY(!m_configured); m_configured = true; m_buffered = move(callback);
}
void Request::set_unbuffered_request_callbacks(HeadersReceived headers, DataReceived data, RequestFinished finish)
{
    VERIFY(!m_configured); m_configured = true;
    m_on_headers = move(headers); m_on_data = move(data); m_on_finish = move(finish);
}
void Request::receive_headers(NonnullRefPtr<HTTP::HeaderList> headers, u32 code)
{
    if (m_finished) return;
    m_headers = move(headers); m_status = code;
    auto callback = move(m_on_headers);
    if (callback) callback(m_headers, m_status, {});
}
void Request::receive_chunk(ReadonlyBytes bytes)
{
    if (m_finished) return;
    m_size += bytes.size();
    if (m_buffered) MUST(m_buffer.try_append(bytes));
    // Copy the callback out so reentrant stop() cannot destroy an executing Function.
    auto callback = move(m_on_data);
    if (callback) callback(bytes);
    if (!m_finished) m_on_data = move(callback);
}
void Request::finish(Optional<NetworkError> error)
{
    if (m_finished) return;
    m_finished = true;
    auto buffered = move(m_buffered); auto callback = move(m_on_finish);
    RequestTimingInfo timing; // Backend timing unavailable, represented by upstream zero defaults.
    if (m_client) m_client->complete(*this);
    if (buffered) buffered(m_size, timing, error, m_headers, m_status, {}, m_buffer);
    else if (callback) callback(m_size, timing, error);
    m_on_data = nullptr; m_on_headers = nullptr; m_buffer.clear();
}
}
