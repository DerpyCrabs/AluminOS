#include "entry.h"
#include <AK/String.h>
#include <LibURL/Parser.h>

extern "C" uint32_t aluminos_native_entry_v1(void)
{
    // Longer than AK's inline storage: exercise real allocation and destruction.
    auto input = AK::String::from_utf8("https://example.com:8443/native-entry?probe=ak#ready"sv);
    if (input.is_error())
        return 1;
    auto owned_input = input.release_value();
    auto parsed = URL::Parser::basic_parse(owned_input.bytes_as_string_view());
    if (!parsed.has_value())
        return 2;
    auto host = parsed->serialized_host();
    if (parsed->scheme() != "https"sv || host != "example.com"sv
        || parsed->port_or_default() != 8443 || parsed->path_segment_count() != 1
        || !parsed->query().has_value() || parsed->query().value() != "probe=ak"sv
        || !parsed->fragment().has_value() || parsed->fragment().value() != "ready"sv)
        return 3;
    return 0; // parsed, host and owned_input destruct before crossing the C ABI.
}
