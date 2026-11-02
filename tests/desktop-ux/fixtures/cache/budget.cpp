#include "CacheBudget.h"
#include <cassert>
#include <cstdint>
#include <vector>
struct Body { size_t length; size_t size() const { return length; } };
struct Entry { Body response_body; uint64_t response_time; };
struct Entries : std::vector<Entry> {
    using std::vector<Entry>::vector;
    void remove(size_t i) { erase(begin()+i); }
    bool is_empty() const { return empty(); }
};
struct Bucket { int key; Entries value; };
struct Map : std::vector<Bucket> {
    using std::vector<Bucket>::vector;
    struct Ref { Entries& entries; Entries& value() { return entries; } };
    Ref get(int key) { for (auto& bucket : *this) if (bucket.key == key) return {bucket.value}; __builtin_abort(); }
    void remove(int key) { for (auto i = begin(); i != end(); ++i) if (i->key == key) { erase(i); return; } __builtin_abort(); }
};
int main()
{
    Map map {{1, {{{10}, 3}, {{20}, 1}}}, {2, {{{30}, 2}}}};
    AluminOSShell::trim_http_cache(map, 45, 10);
    assert(map.size()==2 && map.get(1).value().size()==1);
    assert(map.get(1).value()[0].response_time==3); // remove oldest variant, not whole bucket
    AluminOSShell::trim_http_cache(map, 45, 1);
    assert(map.size()==1 && map[0].key==1);
    AluminOSShell::trim_http_cache(map, 0, 0);
    assert(map.empty());
    for (int i=0;i<1000;++i) {
        AluminOSShell::trim_http_cache(map, 0, 63);
        map.push_back({i, {{{0}, static_cast<uint64_t>(i)}}});
        assert(map.size()<=64); // unfinished/header-only responses are bounded
    }
    assert(map.front().key==936);
    AluminOSShell::trim_http_cache(map, 0, 0);
    AluminOSShell::trim_http_cache(map, 0, 0); // empty cache is valid
}
