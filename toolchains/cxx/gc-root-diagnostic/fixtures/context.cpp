#include <array>
#include <bit>
#include <cassert>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <new>
#include <set>
#include <span>
using u32 = uint32_t;
using u64 = uint64_t;
using i64 = int64_t;
using FlatPtr = uintptr_t;
#define GC_API
#define ALWAYS_INLINE
#define VERIFY(value) assert(value)
#define VERIFY_NOT_REACHED() assert(false)
#define ARCH(name) ARCH_##name
#define ARCH_AARCH64 1
template<class T, class U> constexpr T bit_cast(U const& value) { return std::bit_cast<T>(value); }
template<class T> struct Checked {
    static bool addition_would_overflow(T a, T b, T c) {
        return u64(a) + u64(b) + u64(c) > std::numeric_limits<T>::max();
    }
};
namespace GC { struct Cell; }
#include "nanbox.inc"
struct Value : GC::NanBoxedValue {
    Value() = default;
    explicit Value(u64 encoded) { m_value.encoded = encoded; }
    u64 encoded() const { return m_value.encoded; }
};
Value js_special_empty_value() { return Value(0x7ff9000000000000ULL); }
template<class T> using ReadonlySpan = std::span<T const>;
using ReadonlyBytes = ReadonlySpan<unsigned char>;
namespace GC {
struct Cell {
    struct Visitor {
        virtual ~Visitor() = default;
        virtual void visit_impl(Cell&) = 0;
        virtual void visit_impl(ReadonlySpan<NanBoxedValue>) = 0;
        virtual void visit_possible_values(ReadonlyBytes) = 0;
    };
};
template<class T> using Ptr = T*;
}
using Cell = GC::Cell;
template<class T> struct HashTable : std::set<T> {
    void set(T value) { this->insert(value); }
    void set(Cell& value) { this->insert(&value); }
};
struct ExecutionContext {
#include "constructor.inc"
    Value* registers_and_constants_and_locals_and_arguments() {
        return reinterpret_cast<Value*>(reinterpret_cast<uintptr_t>(this) + sizeof(ExecutionContext));
    }
    u32 registers_and_constants_and_locals_and_arguments_count { 0 };
    std::span<Value> arguments;
};
#include "collector.inc"
int main(int argc, char** argv) {
    assert(argc == 4);
    auto registers = u32(std::strtoul(argv[1], nullptr, 10));
    auto constants = u32(std::strtoul(argv[2], nullptr, 10));
    auto arguments = u32(std::strtoul(argv[3], nullptr, 10));
    constexpr u64 poison = 0xffffffff804433a0ULL;
    alignas(ExecutionContext) std::array<std::byte, sizeof(ExecutionContext) + 8 * sizeof(Value)> storage;
    for (size_t i = 0; i + sizeof(poison) <= storage.size(); i += sizeof(poison))
        std::memcpy(storage.data() + i, &poison, sizeof(poison));
    auto* context = new (storage.data()) ExecutionContext(registers, constants, arguments);
    auto* values = context->registers_and_constants_and_locals_and_arguments();
    for (u32 i = 0; i < registers; ++i)
        assert(values[i].encoded() == js_special_empty_value().encoded());
    // Callers fill arguments before publishing the context; this change must
    // preserve that ownership and avoid overwriting incoming argument values.
    for (auto& argument : context->arguments) {
        assert(argument.encoded() == poison);
        argument = Value(0x7ffa000000000000ULL);
    }
    ExecutionContextRootsCollector collector;
    collector.visit_impl(ReadonlySpan<GC::NanBoxedValue>(reinterpret_cast<GC::NanBoxedValue*>(values),
        context->registers_and_constants_and_locals_and_arguments_count));
    assert(collector.roots.empty() && "pre-bytecode GC sees an uninitialized constant as a Cell");
    if (constants) {
        Cell valid;
        values[registers] = Value(0xfff8000000000000ULL | reinterpret_cast<FlatPtr>(&valid));
        collector.visit_impl(ReadonlySpan<GC::NanBoxedValue>(reinterpret_cast<GC::NanBoxedValue*>(values),
            context->registers_and_constants_and_locals_and_arguments_count));
        assert(collector.roots.size() == 1 && collector.roots.contains(&valid));
    }
    for (auto& argument : context->arguments)
        assert(argument.encoded() == 0x7ffa000000000000ULL);
    context->~ExecutionContext();
}
