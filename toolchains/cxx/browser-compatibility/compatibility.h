#pragma once
#include <LibWeb/Loader/ResourceLoader.h>
#include <LibWeb/Loader/UserAgent.h>

namespace AluminOSBrowser {
// Use Ladybird's normal desktop compatibility identity. An unrecognized OS
// token selects legacy responses on public servers despite the engine's Chrome
// compatibility mode. Keep network identity and navigator properties consistent;
// this changes neither engine features nor any per-origin routing decision.
inline void configure_web_compatibility()
{
    auto& loader = Web::ResourceLoader::the();
    loader.set_user_agent(MUST(String::formatted("Mozilla/5.0 (Linux; {}) {}/{} {}",
        CPU_STRING, BROWSER_NAME, BROWSER_VERSION, SAD_COMPATIBILITY_HACK)));
    loader.set_platform(MUST(String::formatted("Linux {}", CPU_STRING)));
}
}
