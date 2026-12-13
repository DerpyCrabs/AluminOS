#define _WIN32_WINNT 0x0a00
#define _STRICT_STDC 1
#include <winsock2.h>
#include <ws2tcpip.h>
#include <mswsock.h>
#include <iphlpapi.h>
#include "common.h"

static WSADATA data;
static IP_ADAPTER_ADDRESSES adapters[16];
static HANDLE port;
static OVERLAPPED accept_op, read_op;
static char output[128], payload[8];

static void check_packet(OVERLAPPED *op, ULONG_PTR key, DWORD count, DWORD error)
{
    OVERLAPPED *done;
    ULONG_PTR received_key;
    DWORD bytes;
    BOOL ok = GetQueuedCompletionStatus(port, &bytes, &received_key, &done, 1000);
    if (ok != !error || (!ok && GetLastError() != error) || done != op ||
        bytes != count || received_key != key)
        fail("completion packet", GetLastError());
}

static void check_adapters(void)
{
    ULONG n = 0;
    ULONG flags = GAA_FLAG_INCLUDE_PREFIX | GAA_FLAG_INCLUDE_GATEWAYS;
    if (GetAdaptersAddresses(AF_INET, flags, NULL, NULL, &n) != ERROR_BUFFER_OVERFLOW ||
        n > sizeof(adapters) || GetAdaptersAddresses(AF_INET, flags, NULL, adapters, &n))
        fail("adapters", n);
    for (IP_ADAPTER_ADDRESSES *a = adapters; a; a = a->Next) {
        if (a->Length != sizeof(*a) || !a->FirstUnicastAddress || !a->FirstPrefix ||
            !a->AdapterName || !a->FriendlyName || !a->Description)
            fail("adapter layout", a->Length);
        SOCKADDR_IN *ip = (SOCKADDR_IN *)a->FirstUnicastAddress->Address.lpSockaddr;
        if (a->IfType == IF_TYPE_SOFTWARE_LOOPBACK &&
            ip->sin_addr.s_addr == htonl(INADDR_LOOPBACK)) {
            write_str("WIN64 adapters PASS\n");
            return;
        }
    }
    fail("loopback", n);
}

static SOCKET stream(void)
{
    SOCKET s = WSASocketW(AF_INET, SOCK_STREAM, IPPROTO_TCP, NULL, 0, WSA_FLAG_OVERLAPPED);
    if (s == INVALID_SOCKET) fail("socket", WSAGetLastError());
    return s;
}

static void check_record(SOCKET s, WSAEVENT event, long expected)
{
    WSANETWORKEVENTS events;
    if (WaitForSingleObject(event, 500) ||
        WSAEnumNetworkEvents(s, event, &events) || events.lNetworkEvents != expected)
        fail("network event", expected);
    for (int i = 0; i < FD_MAX_EVENTS; ++i)
        if (events.iErrorCode[i]) fail("event error", events.iErrorCode[i]);
    if (WaitForSingleObject(event, 0) != WAIT_TIMEOUT ||
        WSAEnumNetworkEvents(s, event, &events) || events.lNetworkEvents)
        fail("duplicate event", expected);
}

static void check_select(void)
{
    SOCKET listener = stream(), client = stream();
    WSAEVENT incoming = WSACreateEvent(), event = WSACreateEvent();
    SOCKADDR_IN dst = { .sin_family = AF_INET };
    dst.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int size = sizeof(dst);
    if (!incoming || !event || bind(listener, (SOCKADDR *)&dst, size) ||
        getsockname(listener, (SOCKADDR *)&dst, &size) || listen(listener, 1) ||
        WSAEventSelect(listener, incoming, FD_ACCEPT) ||
        WSAEventSelect(client, event, FD_CONNECT) ||
        WaitForSingleObject(event, 0) != WAIT_TIMEOUT ||
        (connect(client, (SOCKADDR *)&dst, size) && WSAGetLastError() != WSAEWOULDBLOCK))
        fail("event select", WSAGetLastError());
    check_record(client, event, FD_CONNECT);
    check_record(listener, incoming, FD_ACCEPT);
    SOCKET peer = accept(listener, NULL, NULL);
    if (peer == INVALID_SOCKET || WSAEventSelect(client, event, FD_READ | FD_WRITE | FD_CLOSE))
        fail("select peer", WSAGetLastError());
    check_record(client, event, FD_WRITE);
    if (send(peer, "ab", 2, 0) != 2) fail("send event", WSAGetLastError());
    check_record(client, event, FD_READ);
    if (recv(client, payload, 1, 0) != 1 || payload[0] != 'a') fail("first byte", 0);
    check_record(client, event, FD_READ);
    if (recv(client, payload, 1, 0) != 1 || payload[0] != 'b' ||
        WaitForSingleObject(event, 0) != WAIT_TIMEOUT) fail("last byte", 0);
    closesocket(peer);
    check_record(client, event, FD_CLOSE);
    closesocket(client);
    closesocket(listener);
    WSACloseEvent(event);
    WSACloseEvent(incoming);
    write_str("WIN64 socket_events PASS\n");
}

static void check_datagrams(void)
{
    SOCKET rx = WSASocketW(AF_INET, SOCK_DGRAM, IPPROTO_UDP, NULL, 0, WSA_FLAG_OVERLAPPED);
    SOCKET tx = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    SOCKADDR_IN dst = { .sin_family = AF_INET }, src, peer;
    dst.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int size = sizeof(dst), len = sizeof(src);
    if (rx == INVALID_SOCKET || tx == INVALID_SOCKET ||
        bind(rx, (SOCKADDR *)&dst, size) || getsockname(rx, (SOCKADDR *)&dst, &size) ||
        CreateIoCompletionPort((HANDLE)rx, port, 45, 0) != port)
        fail("datagram setup", WSAGetLastError());
    DWORD flags = 0, n;
    WSABUF buffers[2] = {{1, payload}, {3, payload + 2}};
    if (WSARecvFrom(rx, buffers, 2, NULL, &flags, (SOCKADDR *)&src, &len,
                    &read_op, NULL) != SOCKET_ERROR || WSAGetLastError() != WSA_IO_PENDING)
        fail("pending datagram", WSAGetLastError());
    buffers[0].buf = NULL;
    if (!PostQueuedCompletionStatus(port, 7, 46, &accept_op)) fail("post", GetLastError());
    check_packet(&accept_op, 46, 7, 0);
    if (sendto(tx, "abcd", 4, 0, (SOCKADDR *)&dst, size) != 4 ||
        getsockname(tx, (SOCKADDR *)&peer, &size))
        fail("send datagram", WSAGetLastError());
    check_packet(&read_op, 45, 4, 0);
    if (len != sizeof(src) || src.sin_family != AF_INET || src.sin_port != peer.sin_port ||
        src.sin_addr.s_addr != dst.sin_addr.s_addr || payload[0] != 'a' ||
        !mem_eq(payload + 2, "bcd", 3))
        fail("datagram source or buffers", len);
    if (WSARecv(rx, buffers + 1, 1, NULL, &flags, &read_op, NULL) != SOCKET_ERROR ||
        WSAGetLastError() != WSA_IO_PENDING ||
        sendto(tx, "long", 4, 0, (SOCKADDR *)&dst, size) != 4)
        fail("datagram truncate", WSAGetLastError());
    check_packet(&read_op, 45, 0, WSAEMSGSIZE);
    if (WSAGetOverlappedResult(rx, &read_op, &n, FALSE, &flags) ||
        WSAGetLastError() != WSAEMSGSIZE || !mem_eq(payload + 2, "lon", 3))
        fail("datagram truncation result", WSAGetLastError());
    if (sendto(tx, "z", 1, 0, (SOCKADDR *)&dst, size) != 1 ||
        WSARecv(rx, buffers + 1, 1, &n, &flags, &read_op, NULL) ||
        n != 1 || payload[2] != 'z')
        fail("immediate datagram", WSAGetLastError());
    check_packet(&read_op, 45, 1, 0);
    closesocket(rx);
    closesocket(tx);
    write_str("WIN64 datagram_iocp PASS\n");
}

static void table_client(const char *digits)
{
    unsigned port_number = 0;
    while (*digits >= '0' && *digits <= '9')
        port_number = port_number * 10 + (*digits++ - '0');
    SOCKADDR_IN dst = { .sin_family = AF_INET, .sin_port = htons(port_number) };
    dst.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    SOCKET s = stream();
    if (connect(s, (SOCKADDR *)&dst, sizeof(dst)) || recv(s, payload, 1, 0) != 1)
        fail("table client", WSAGetLastError());
    closesocket(s);
    WSACleanup();
    ExitProcess(0);
}

static void check_table(void)
{
    static WCHAR path[512], cmd[] = L"socket_iocp.exe table 00000";
    static STARTUPINFOW info;
    static PROCESS_INFORMATION child;
    static DWORD storage[256];
    SOCKET listener = stream();
    SOCKADDR_IN dst = { .sin_family = AF_INET }, src;
    dst.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int size = sizeof(dst);
    if (bind(listener, (SOCKADDR *)&dst, size) || listen(listener, 1) ||
        getsockname(listener, (SOCKADDR *)&dst, &size))
        fail("table listener", WSAGetLastError());
    unsigned number = ntohs(dst.sin_port);
    for (int i = sizeof(cmd)/sizeof(*cmd) - 2; number; --i, number /= 10)
        cmd[i] = '0' + number % 10;
    info.cb = sizeof(info);
    if (!GetModuleFileNameW(NULL, path, 512) ||
        !CreateProcessW(path, cmd, NULL, NULL, FALSE, 0, NULL, NULL, &info, &child))
        fail("table spawn", GetLastError());
    SOCKET peer = accept(listener, (SOCKADDR *)&src, &size);
    if (peer == INVALID_SOCKET) fail("table accept", WSAGetLastError());
    DWORD len = 0;
    if (GetExtendedTcpTable(NULL, &len, TRUE, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0)
            != ERROR_INSUFFICIENT_BUFFER || len > sizeof(storage) ||
        GetExtendedTcpTable(storage, &len, TRUE, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0))
        fail("tcp table", len);
    MIB_TCPTABLE_OWNER_PID *table = (void *)storage;
    unsigned found = 0;
    for (DWORD i = 0; i < table->dwNumEntries; ++i) {
        MIB_TCPROW_OWNER_PID *r = &table->table[i];
        if (r->dwLocalAddr != dst.sin_addr.s_addr) continue;
        if (r->dwState == MIB_TCP_STATE_LISTEN && r->dwLocalPort == dst.sin_port &&
            r->dwOwningPid == GetCurrentProcessId()) found |= 1;
        if (r->dwState != MIB_TCP_STATE_ESTAB || r->dwRemoteAddr != src.sin_addr.s_addr) continue;
        if (r->dwLocalPort == src.sin_port && r->dwRemotePort == dst.sin_port &&
            r->dwOwningPid == child.dwProcessId) found |= 2;
        if (r->dwLocalPort == dst.sin_port && r->dwRemotePort == src.sin_port &&
            r->dwOwningPid == GetCurrentProcessId()) found |= 4;
    }
    if (send(peer, "x", 1, 0) != 1 || WaitForSingleObject(child.hProcess, 2000) || found != 7)
        fail("tcp owners", found);
    closesocket(peer);
    closesocket(listener);
    CloseHandle(child.hProcess);
    CloseHandle(child.hThread);
    write_str("WIN64 tcp_owners PASS\n");
}

void mainCRTStartup(void)
{
    if (WSAStartup(MAKEWORD(2,2), &data)) fail("startup", WSAGetLastError());
    const char *args = GetCommandLineA();
    while (*args && *args != ' ') ++args;
    if (*args && mem_eq(args, " table ", 7)) table_client(args + 7);
    check_adapters();
    check_select();
    check_table();
    SOCKET listener = stream(), client = stream(), target = stream();
    SOCKADDR_IN addr = { .sin_family = AF_INET };
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int size = sizeof(addr);
    if (bind(listener, (SOCKADDR *)&addr, size) || listen(listener, 8) ||
        getsockname(listener, (SOCKADDR *)&addr, &size) || !addr.sin_port)
        fail("listen", WSAGetLastError());
    port = CreateIoCompletionPort((HANDLE)listener, NULL, 42, 0);
    if (!port || !SetFileCompletionNotificationModes((HANDLE)listener, 3))
        fail("port", GetLastError());
    GUID guid = WSAID_ACCEPTEX;
    LPFN_ACCEPTEX accept_ex;
    DWORD n, flags = 0;
    if (WSAIoctl(listener, SIO_GET_EXTENSION_FUNCTION_POINTER, &guid, sizeof(guid),
            &accept_ex, sizeof(accept_ex), &n, NULL, NULL))
        fail("extension", WSAGetLastError());
    if (accept_ex(listener, target, output, 0, 32, 32, &n, &accept_op) ||
        WSAGetLastError() != ERROR_IO_PENDING)
        fail("pending accept", WSAGetLastError());
    if (connect(client, (SOCKADDR *)&addr, size))
        fail("connect", WSAGetLastError());
    check_packet(&accept_op, 42, 0, 0);
    if (setsockopt(target, SOL_SOCKET, SO_UPDATE_ACCEPT_CONTEXT, (char *)&listener, sizeof(listener)) ||
        CreateIoCompletionPort((HANDLE)target, port, 43, 0) != port)
        fail("accept context", GetLastError());
    WSABUF buffers[2] = {{2, payload}, {4, payload + 3}};
    read_op.hEvent = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!read_op.hEvent || WSARecv(target, buffers, 2, NULL, &flags, &read_op, NULL) != SOCKET_ERROR ||
        WSAGetLastError() != ERROR_IO_PENDING ||
        WSAGetOverlappedResult(target, &read_op, &n, FALSE, &flags) ||
        WSAGetLastError() != WSA_IO_INCOMPLETE)
        fail("pending receive", WSAGetLastError());
    buffers[0].buf = NULL;
    if (send(client, "abcde", 5, 0) != 5 || WaitForSingleObject(read_op.hEvent, 500) ||
        !WSAGetOverlappedResult(target, &read_op, &n, TRUE, &flags) ||
        n != 5 || !mem_eq(payload, "ab\0cde", 6))
        fail("receive", WSAGetLastError());
    check_packet(&read_op, 43, 5, 0);
    if (WSARecv(target, &buffers[1], 1, NULL, &flags, &read_op, NULL) != SOCKET_ERROR ||
        WSAGetLastError() != ERROR_IO_PENDING || !CancelIoEx((HANDLE)target, &read_op))
        fail("cancel receive", GetLastError());
    check_packet(&read_op, 43, 0, ERROR_OPERATION_ABORTED);
    closesocket(client);
    closesocket(target);
    client = stream();
    target = stream();
    if (connect(client, (SOCKADDR *)&addr, size) || send(client, "test", 4, 0) != 4 ||
        !accept_ex(listener, target, output, 8, 32, 32, &n, &accept_op) ||
        n != 4 || !mem_eq(output, "test", 4))
        fail("immediate accept", WSAGetLastError());
    OVERLAPPED *done;
    ULONG_PTR key;
    if (GetQueuedCompletionStatus(port, &n, &key, &done, 0) || GetLastError() != WAIT_TIMEOUT || done)
        fail("skip on success", GetLastError());
    closesocket(client);
    closesocket(target);
    closesocket(listener);
    check_datagrams();
    CloseHandle(read_op.hEvent);
    CloseHandle(port);
    WSACleanup();
    write_str("WIN64 socket_iocp PASS\n");
    ExitProcess(0);
}
