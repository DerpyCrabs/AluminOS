// Syntax contains tokens and strings only. Never retain a Realm, Document,
// CSSRule or computed StyleValue: conversion belongs to each caller's context.
namespace Web::CSS::Parser {
namespace {
struct CachedStyleSyntax final : RefCounted<CachedStyleSyntax> {
    String source;
    Vector<Rule> rules;
};
}
GC::Ref<CSS::CSSStyleSheet> Parser::parse_cached_stylesheet(ParsingParams const& context, StringView input, Optional<::URL::URL> location, GC::Ptr<MediaList> media_list)
{
    // Non-top-level contexts have different syntax validity rules. Small inline
    // sheets are cheaper to parse than retain; cap both entry count and input.
    constexpr size_t max_source_bytes = 512 * 1024;
    constexpr size_t max_entry_bytes = 256 * 1024;
    if (input.length() < 4096 || input.length() > max_entry_bytes
        || !context.rule_context.is_empty() || !context.value_context.is_empty()
        || !context.declared_namespaces.is_empty() || context.mode != ParsingMode::Normal)
        return create(context, input).parse_as_css_stylesheet(move(location), media_list);

    static thread_local Vector<NonnullRefPtr<CachedStyleSyntax>> cache;
    RefPtr<CachedStyleSyntax> syntax;
    for (size_t i = 0; i < cache.size(); ++i) {
        if (cache[i]->source.bytes_as_string_view() == input) {
            syntax = cache[i];
            cache.remove(i);
            cache.append(*syntax);
            break;
        }
    }
    if (!syntax) {
        syntax = adopt_ref(*new CachedStyleSyntax);
        syntax->source = MUST(String::from_utf8(input));
        auto parser = create(context, input);
        syntax->rules = parser.parse_a_stylesheet(parser.m_token_stream, {}).rules;
        size_t bytes = input.length();
        for (auto const& entry : cache)
            bytes += entry->source.bytes_as_string_view().length();
        while (!cache.is_empty() && (cache.size() >= 4 || bytes > max_source_bytes)) {
            bytes -= cache.first()->source.bytes_as_string_view().length();
            cache.remove(0);
        }
        cache.append(*syntax);
    }
    // Keep an owning reference across conversion, including reentrant parses
    // that may evict this entry. CSSOM objects are always freshly allocated.
    Parser parser { context, {} };
    auto rule_list = CSSRuleList::create(parser.realm(), parser.convert_rules(syntax->rules));
    if (!media_list)
        media_list = MediaList::create(parser.realm(), {});
    return CSSStyleSheet::create(parser.realm(), rule_list, *media_list, move(location));
}
}
