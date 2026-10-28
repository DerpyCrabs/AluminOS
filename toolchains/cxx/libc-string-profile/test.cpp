#include "string-profile.h"
#include <assert.h>
int main()
{
    using namespace libc_string_profile;
    for (unsigned i=0; i<static_cast<unsigned>(Category::Count); ++i) {
        auto cat = static_cast<Category>(i);
        count(cat, 17);
        auto s = snapshot(cat); assert(s.calls == 0 && s.bound_bytes == 0);
    }
    enable(true);
    for (unsigned i=0; i<static_cast<unsigned>(Category::Count); ++i) {
        auto cat = static_cast<Category>(i);
        count(cat); count(cat, 19);
        auto s = snapshot(cat); assert(s.calls == 2 && s.bound_bytes == 19);
    }
    enable(false);
    count(Category::Memchr, 99);
    auto s = snapshot(Category::Memchr); assert(s.calls == 2 && s.bound_bytes == 19);
}
