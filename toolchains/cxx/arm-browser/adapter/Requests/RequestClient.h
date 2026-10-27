#pragma once
#include <AK/HashMap.h>
#include <AK/RefCounted.h>
#include <AK/Weakable.h>
#include <LibCore/Proxy.h>
#include <LibHTTP/Cache/CacheMode.h>
#include <LibRequests/Request.h>
#include <LibRequests/WebSocket.h>
#include <RequestServer/CacheLevel.h>
#include <LibURL/URL.h>
namespace Requests {
class RequestClient final : public RefCounted<RequestClient>, public Weakable<RequestClient> {
public:
    static NonnullRefPtr<RequestClient> create() { return adopt_ref(*new RequestClient); }
    ~RequestClient();
    RefPtr<Request> start_request(ByteString const&, URL::URL const&, Optional<HTTP::HeaderList const&> = {}, ReadonlyBytes = {}, HTTP::CacheMode = HTTP::CacheMode::Default, Core::ProxyData const& = {});
    void ensure_connection(URL::URL const&, RequestServer::CacheLevel);
    bool stop_request(Request&);
    void complete(Request& request) { m_requests.remove(request.id()); }
    Function<void()> on_request_server_died;
private:
    RequestClient() = default;
    HashMap<u64, NonnullRefPtr<Request>> m_requests;
};
}
