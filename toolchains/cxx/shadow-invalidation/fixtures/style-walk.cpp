#include <cassert>
#include <cstdio>
#include <cstring>
#include <initializer_list>
#include <vector>
namespace CSS {
struct RequiredInvalidationAfterStyleChange {
    bool relayout = false, rebuild_layout_tree = false, paint = false;
    bool is_none() const { return !relayout && !rebuild_layout_tree && !paint; }
    RequiredInvalidationAfterStyleChange& operator|=(RequiredInvalidationAfterStyleChange const& other) {
        relayout |= other.relayout; rebuild_layout_tree |= other.rebuild_layout_tree; paint |= other.paint; return *this;
    }
};
struct StyleComputer { int ancestors = 0; template<class T> void push_ancestor(T const&) { ++ancestors; } template<class T> void pop_ancestor(T const&) { --ancestors; } };
}
namespace DOM { struct Element; }
enum class SetNeedsLayoutReason { StyleChange };
enum class SetNeedsLayoutTreeUpdateReason { StyleChange };
enum class IterationDecision { Continue };
struct Document { bool full = false; bool needs_full_style_update() const { return full; } };
struct LayoutNode { void set_needs_layout_update(SetNeedsLayoutReason) {} };
struct Properties { struct Display { bool is_none() const { return false; } }; Display display() const { return {}; } };
struct Node {
    Document& doc; bool element; bool dirty = false, descendants_dirty = false;
    std::vector<Node*> children; Node* parent = nullptr;
    explicit Node(Document& doc, bool element = false) : doc(doc), element(element) {}
    virtual ~Node() = default;
    Document& document() { return doc; }
    bool is_element() const { return element; }
    bool needs_style_update() const { return dirty; }
    bool child_needs_style_update() const { return descendants_dirty; }
    void set_needs_style_update(bool value) { dirty = value; }
    void set_child_needs_style_update(bool value) { descendants_dirty = value; }
    LayoutNode* layout_node() { return nullptr; }
    DOM::Element* parent_element();
    void set_needs_layout_tree_update(bool, SetNeedsLayoutTreeUpdateReason) {}
    template<class F> void for_each_child(F&& fn) { for (auto child : children) fn(*child); }
    void append(Node& child) { children.push_back(&child); child.parent = this; }
};
namespace DOM {
struct Element : Node {
    Node* shadow = nullptr; bool uses_var = false, changes_custom = false;
    CSS::RequiredInvalidationAfterStyleChange change;
    int full_updates = 0, inherited_updates = 0;
    explicit Element(Document& doc) : Node(doc, true) {}
    CSS::RequiredInvalidationAfterStyleChange recompute_style(bool& custom) { ++full_updates; custom = changes_custom; return change; }
    CSS::RequiredInvalidationAfterStyleChange recompute_inherited_style() { ++inherited_updates; return change; }
    Properties const* computed_properties() const { static Properties props; return &props; }
    bool style_uses_var_css_function() const { return uses_var; }
    Node* shadow_root() { return shadow; }
};
}
using DOM::Element;
DOM::Element* Node::parent_element() { return parent && parent->is_element() ? static_cast<DOM::Element*>(parent) : nullptr; }
template<class T> bool is(Node const& node) { return node.is_element(); }
#include "function.inc"

static void reason(bool inherited, bool custom, bool rebuild) {
    Document document;
    Element host(document), inner(document), text_host(document), nested_inner(document), light_child(document);
    Node shadow(document), nested_shadow(document);
    host.shadow = &shadow; shadow.append(inner); inner.append(text_host); text_host.shadow = &nested_shadow; nested_shadow.append(nested_inner);
    host.append(light_child);
    host.dirty = true; host.changes_custom = custom; host.change.paint = inherited; host.change.rebuild_layout_tree = rebuild;
    // A descendant can set a custom property without itself depending on one;
    // custom-variable invalidation must cross both shadow-root fragments.
    inner.uses_var = custom; text_host.uses_var = custom; nested_inner.uses_var = custom; light_child.uses_var = custom;
    inner.change.paint = inherited; text_host.change.paint = inherited;
    inner.change.rebuild_layout_tree = rebuild; text_host.change.rebuild_layout_tree = rebuild;
    CSS::StyleComputer computer;
    (void)update_style_recursively(host, computer, false, false, false);
    assert(computer.ancestors == 0);
    assert(host.full_updates == 1);
    if (rebuild || custom) {
        assert(inner.full_updates == 1 && text_host.full_updates == 1 && nested_inner.full_updates == 1 && light_child.full_updates == 1);
    } else {
        assert(inner.inherited_updates == 1 && text_host.inherited_updates == 1 && nested_inner.inherited_updates == 1 && light_child.inherited_updates == 1);
    }
}
static void unchanged_and_explicit_paths() {
    Document document;
    Element host(document), inner(document), child(document);
    Node shadow(document); host.shadow = &shadow; shadow.append(inner); host.append(child);
    CSS::StyleComputer computer;
    (void)update_style_recursively(host, computer, false, false, false);
    assert(!host.full_updates && !inner.full_updates && !inner.inherited_updates && !child.full_updates);
    host.descendants_dirty = true; shadow.descendants_dirty = true; inner.dirty = true;
    (void)update_style_recursively(host, computer, false, false, false);
    assert(inner.full_updates == 1 && !child.full_updates && !child.inherited_updates);
    document.full = true;
    (void)update_style_recursively(host, computer, false, false, false);
    assert(host.full_updates == 1 && inner.full_updates == 2 && child.full_updates == 1);
    assert(computer.ancestors == 0);
}
int main(int argc, char** argv) {
    assert(argc == 2);
    if (!std::strcmp(argv[1], "inherited")) reason(true, false, false);
    else if (!std::strcmp(argv[1], "custom")) reason(false, true, false);
    else if (!std::strcmp(argv[1], "rebuild")) reason(false, false, true);
    else { assert(!std::strcmp(argv[1], "unchanged")); unchanged_and_explicit_paths(); }
    std::puts("PASS production Document style walk");
}
