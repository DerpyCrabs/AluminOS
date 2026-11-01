#include <algorithm>
#include <cassert>
#include <memory>
#include <optional>
#include <string>
#include <unordered_set>
#include <utility>
#include <vector>
using Utf16FlyString = std::string;
template<class T> struct Vector : std::vector<T> {
    using std::vector<T>::vector;
    bool is_empty() const { return this->empty(); }
    template<class F> bool contains(F f) { return std::any_of(this->begin(), this->end(), f); }
};
template<class T> struct HashTable {
    std::unordered_set<T> values;
    void set(T const& value) { values.insert(value); }
    bool contains(T const& value) const { return values.contains(value); }
};
struct Identifier { std::string name; auto const& string() const { return name; } };
struct ExportEntry {
    enum class Kind { NamedExport, EmptyNamedExport };
    std::optional<std::string> local_or_import_name;
    Kind kind = Kind::NamedExport;
    bool remote = false;
    bool is_module_request() const { return remote; }
};
struct Export {
    Vector<ExportEntry> names;
    bool statement = false;
    int position = 0;
    bool has_statement() const { return statement; }
    auto& entries() { return names; }
    struct Range { int start; };
    Range source_range() { return { position }; }
};
struct Import {
    struct Entry { std::string local_name; };
    Vector<Entry> names;
    auto const& entries() const { return names; }
    bool has_bound_name(std::string const& name) { return names.contains([&](auto const& e) { return e.local_name == name; }); }
};
struct Program {
    Vector<Identifier> lexical, vars;
    Vector<std::shared_ptr<Export>> exports_;
    Vector<std::shared_ptr<Import>> imports_;
    size_t visits = 0;
    auto& exports() { return exports_; }
    auto& imports() { return imports_; }
    template<class F> int for_each_lexically_declared_identifier(F f) {
        for (auto const& id : lexical) { ++visits; f(id); } return 0;
    }
    template<class F> int for_each_var_declared_identifier(F f) {
        for (auto const& id : vars) { ++visits; f(id); } return 0;
    }
};
struct String {
    static std::string formatted(char const*, std::optional<std::string> const& value) { return *value; }
};
#define MUST(x) (x)
struct Parser {
    std::vector<std::pair<std::string, int>> errors;
    void syntax_error(std::string name, int position) { errors.emplace_back(name, position); }
    void validate(Program& program) {
#include "validation.inc"
    }
};
int main() {
    Program p;
    auto exports = std::make_shared<Export>();
    exports->position = 17;
    for (int i = 0; i < 2048; ++i) {
        auto name = "binding" + std::to_string(i);
        (i % 2 ? p.vars : p.lexical).push_back({name});
        exports->names.push_back({name});
    }
    p.vars.push_back({"binding1"}); // Repeated var declarations are legal.
    p.lexical.push_back({"имя"});
    auto imports = std::make_shared<Import>();
    imports->names.push_back({"importedAlias"});
    p.imports_.push_back(imports);
    for (auto name : {"имя", "importedAlias", "missingFirst", "missingSecond"})
        exports->names.push_back({std::string(name)});
    p.exports_.push_back(exports);
    Parser parser;
    parser.validate(p);
    assert((parser.errors == std::vector<std::pair<std::string,int>>{{"missingFirst",17},{"missingSecond",17}}));
#ifdef REQUIRE_LINEAR
    assert(p.visits == p.lexical.size() + p.vars.size());
#endif
    // A fresh module cannot reuse another module's names.
    Program next;
    auto invalid = std::make_shared<Export>();
    invalid->names.push_back({std::string("binding1")});
    next.exports_.push_back(invalid);
    parser.errors.clear(); parser.validate(next);
    assert(parser.errors.size() == 1);
    Program empty; empty.vars.push_back({"unused"});
    parser.errors.clear(); parser.validate(empty);
    assert(parser.errors.empty() && empty.visits == 0);
}
