#pragma once
#include <AK/Badge.h>
#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/RefCounted.h>
#include <AK/WeakPtr.h>
#include <LibHTTP/HeaderList.h>
#include <LibRequests/NetworkError.h>
#include <LibRequests/RequestTimingInfo.h>
namespace Requests {
class RequestClient;
class Request final : public RefCounted<Request> {
public:
    struct CertificateAndKey { ByteString certificate; ByteString key; };
    using BufferedRequestFinished = Function<void(u64, RequestTimingInfo const&, Optional<NetworkError> const&, NonnullRefPtr<HTTP::HeaderList>, Optional<u32>, Optional<String>, ReadonlyBytes)>;
    using HeadersReceived = Function<void(NonnullRefPtr<HTTP::HeaderList>, Optional<u32>, Optional<String> const&)>;
    using DataReceived = Function<void(ReadonlyBytes)>;
    using RequestFinished = Function<void(u64, RequestTimingInfo const&, Optional<NetworkError>)>;
    Request(RequestClient&, u64);
    u64 id() const { return m_id; }
    bool stop();
    void set_buffered_request_finished_callback(BufferedRequestFinished);
    void set_unbuffered_request_callbacks(HeadersReceived, DataReceived, RequestFinished);
    Function<CertificateAndKey()> on_certificate_requested;
    void receive_headers(NonnullRefPtr<HTTP::HeaderList>, u32);
    void receive_chunk(ReadonlyBytes);
    void finish(Optional<NetworkError>);
private:
    WeakPtr<RequestClient> m_client;
    u64 m_id;
    bool m_finished { false };
    bool m_configured { false };
    u64 m_size { 0 };
    NonnullRefPtr<HTTP::HeaderList> m_headers { HTTP::HeaderList::create() };
    Optional<u32> m_status;
    ByteBuffer m_buffer;
    BufferedRequestFinished m_buffered;
    HeadersReceived m_on_headers;
    DataReceived m_on_data;
    RequestFinished m_on_finish;
};
}
