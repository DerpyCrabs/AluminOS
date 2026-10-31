#include <array>
#include <bit>
#include <cassert>
#include <cstdint>
#include <map>
#include <set>
#include <span>
#include <string>
#include <vector>
using FlatPtr = uintptr_t;
using u64 = uint64_t;
template<class T, class U> T bit_cast(U const& value) { return std::bit_cast<T>(value); }
template<class T> using ReadonlySpan = std::span<T const>;
using ReadonlyBytes = ReadonlySpan<unsigned char>;
#define VERIFY_NOT_REACHED() assert(false)
namespace GC {
struct NanBoxedValue;
struct Cell {
    struct Visitor {
        virtual ~Visitor() = default;
        virtual void visit_impl(Cell&) = 0;
        virtual void visit_impl(ReadonlySpan<NanBoxedValue>) = 0;
        virtual void visit_possible_values(ReadonlyBytes) = 0;
    };
};
template<class T> using Ptr = T*;
struct NanBoxedValue {
    u64 encoded;
    bool is_cell() const { return (encoded & 0xfff8000000000000ULL) == 0xfff8000000000000ULL; }
    Cell& as_cell() const { return *reinterpret_cast<Cell*>(encoded & 0xffffffffffffULL); }
};
}
using Cell = GC::Cell;
template<class T> struct HashTable : std::set<T> {
    void set(T v) { this->insert(v); }
    void set(Cell& v) { this->insert(&v); }
};
struct Reference { void* ptr() const { return nullptr; } };
struct ExecutionContext {
    std::array<GC::NanBoxedValue, 2> owned;
    std::span<GC::NanBoxedValue> arguments;
    Reference function, realm, lexical_environment, variable_environment, m_rare_data;
    auto registers_and_constants_and_locals_and_arguments_span() { return std::span(owned); }
};
std::vector<std::map<std::string, u64>> records;
namespace AluminosRetention12 {
struct Log {
    std::map<std::string, u64> fields;
    explicit Log(char const*) { }
    void field(char const* name, u64 value) { fields[name] = value; }
    void emit() { records.push_back(fields); }
};
}
bool active = true;
extern "C" bool aluminos_gc_root_is_outside(uintptr_t pointer) { return active && pointer > 0x40000000000ULL; }
#include "collector.inc"
int main() {
    ExecutionContext context;
    context.owned = {{{0xffffffff804433a0ULL}, {0x3ff0000000000000ULL}}};
    context.arguments = std::span(context.owned).subspan(1);
    ExecutionContextRootsCollector visitor;
#ifdef DIAGNOSTIC
    visitor.context = &context;
#endif
    visitor.visit_impl(context.owned);
    auto* bad = reinterpret_cast<Cell*>(uintptr_t(0xffff804433a0ULL));
    assert(visitor.roots.size() == 1 && visitor.roots.contains(bad));
    assert(records.size() == 1);
    auto const& row = records.back();
    assert(row.at("context") == reinterpret_cast<FlatPtr>(&context));
    assert(row.at("cell") == reinterpret_cast<FlatPtr>(bad));
    assert(row.at("source") == 1 && row.at("index") == 0 && row.at("count") == 2);
    assert(row.at("encoded") == 0xffffffff804433a0ULL);
    assert(row.at("span") == reinterpret_cast<FlatPtr>(context.owned.data()));
    assert(row.at("owned") == row.at("span") && row.at("owned-count") == 2);
    assert(row.at("args") == reinterpret_cast<FlatPtr>(context.arguments.data()) && row.at("arg-count") == 1);
    visitor.visit_impl(*bad);
    assert(records.size() == 2 && records.back().at("source") == 0);
    active = false;
    visitor.visit_impl(*bad);
    assert(records.size() == 2 && visitor.roots.contains(bad));
}
