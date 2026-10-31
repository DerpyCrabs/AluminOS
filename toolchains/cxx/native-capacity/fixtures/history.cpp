#include <cassert>
#include <cstdint>
#include <limits>
#include <iostream>
#include <string>
#include <vector>
#include <utility>
using u32=uint32_t;using std::move;
template<class T>using NumericLimits=std::numeric_limits<T>;
#include <aluminos/interaction-v1.h>
constexpr const char* operator""_fly_string(char const* p,size_t){return p;}
namespace Web {namespace Bindings {enum class SelectionMode{End};}namespace DOM {enum class StyleInvalidationReason{EditingInsertion};}}
struct Text {std::string s;bool operator!=(Text const& o)const{return s!=o.s;}size_t length_in_code_units()const{return s.size();}};
struct TextNode{void invalidate_style(Web::DOM::StyleInvalidationReason){}};
struct Result {bool is_exception(){return false;}};
struct Editor {Text value;u32 start=0,end=0;Text relevant_value(){return value;}u32 selection_start(){return start;}u32 selection_end(){return end;}Result set_range_text(Text replacement,int,size_t,Web::Bindings::SelectionMode){value=move(replacement);return {};}void set_the_selection_range(u32 a,u32 b){start=a;end=b;}TextNode* form_associated_element_to_text_node(){return nullptr;}void did_edit_text_node(const char*,int){}};
struct Ptr {Editor* p;Editor* ptr()const{return p;}};
template<class T>struct Vector:std::vector<T>{void remove(size_t i){this->erase(this->begin()+i);}void append(T t){this->push_back(move(t));}};
struct Transaction{Ptr editor;Text before,after;u32 start,end,after_start,after_end;};
struct Interaction {Editor editor;Ptr m_editor{&editor};Vector<Transaction> m_undo,m_redo;Editor* control(){return &editor;}bool beforeinput(const char*,int,Text const&,u32,u32){return true;}
#include "actual-valid.inc"
void commit(Text before,Text after){auto* target=control();u32 start=target->selection_start(),end=target->selection_end();
#include "actual-commit.inc"
}
#include "actual-history.inc"
};
int main(){Interaction state;state.editor.value={"0"};for(int i=1;i<=128;++i){auto before=state.editor.value;state.editor.value={std::to_string(i)};state.commit(before,state.editor.value);}assert(state.m_undo.size()==128);for(int i=127;i>=0;--i){assert(state.history(false)==0);assert(state.editor.value.s==std::to_string(i));}assert(state.history(false)==ALUMINOS_INTERACTION_EDIT_REJECTED);assert(state.m_redo.size()==128);for(int i=1;i<=128;++i){assert(state.history(true)==0);assert(state.editor.value.s==std::to_string(i));}assert(state.history(true)==ALUMINOS_INTERACTION_EDIT_REJECTED);assert(state.m_undo.size()==128);AluminosInteractionEdit edits[9]{};AluminosInteractionEdits batch{edits,9,nullptr,[](void*){}};assert(Interaction::valid(batch));std::cout<<"PASS actual NativeView commit + 128 undo/redo + nine-edit validation\n";}
