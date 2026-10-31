// Actual Interaction methods and pointer ingress, linked to the real Rust ABI.
#include <aluminos/interaction-v1.h>
#include <aluminos/browser-v1.h>
#include <cassert>
#include <cstdint>
#include <functional>
#include <iostream>
#include <limits>
#include <span>
#include <string>
#include <unordered_set>
#include <utility>
#include <vector>
using u32=uint32_t;using u64=uint64_t;using i64=int64_t;using std::move;
#define VERIFY assert
class ScopeGuard {std::function<void()> fn;public:template<class F> ScopeGuard(F f):fn(f){}~ScopeGuard(){fn();}};
template<class T>using ReadonlySpan=std::span<const T>;
struct Text {std::string value;Text& operator=(std::nullptr_t){value.clear();return *this;}bool is_empty()const{return value.empty();}bool operator!=(Text const& other)const{return value!=other.value;}};
namespace GC {
template<class T>struct Ptr {T* p=nullptr;Ptr()=default;Ptr(std::nullptr_t){}Ptr(T* v):p(v){}T* ptr()const{return p;}T* operator->()const{return p;}explicit operator bool()const{return p;}bool operator!=(T* other)const{return p!=other;}};
}
namespace Web {
class PageClient;struct Page;
namespace DOM {
struct Document;
struct Node {Document* doc;u64 identity;bool connected=true;virtual ~Node()=default;Document& document(){return *doc;}bool is_connected()const{return connected;}u64 unique_id()const{return identity;}};
struct Document {Page* host;Node* focus=nullptr;bool active=true;Page& page(){return *host;}bool is_fully_active()const{return active;}GC::Ptr<Node> focused_area(){return focus;}bool active_input_events_target(){return false;}};
}
struct Navigable {DOM::Document* doc=nullptr;GC::Ptr<DOM::Document> active_document(){return doc;}};
struct Queue {size_t count=0;bool is_empty()const{return count==0;}};
struct Page {PageClient* owner;Navigable navigable;PageClient& client(){return *owner;}Navigable& focused_navigable(){return navigable;}};
class PageClient {public:bool open=true;Queue queue;Page own_page{this,{}};bool is_connection_open()const{return open;}Queue& input_event_queue(){return queue;}Page& page(){return own_page;}};
namespace HTML {
struct FormAssociatedTextControlElement:DOM::Node {bool is_mutable(){return true;}void* form_associated_element_to_text_node(){return this;}Text relevant_value(){return {};}u32 selection_start(){return 0;}u32 selection_end(){return 0;}void select_all(){}};
struct HTMLInputElement:FormAssociatedTextControlElement {bool can_have_text_editing_cursor(){return true;}};
}
namespace UIEvents {using MouseButton=u32;using KeyModifier=u32;}
struct MouseEvent {enum class Type {MouseDown,MouseUp,MouseMove,MouseLeave,MouseWheel,DoubleClick};Type type;std::pair<int,int> position,screen_position;u32 button,buttons,modifiers;int wheel_delta_x,wheel_delta_y;};
}
template<class T,class U>T* as_if(U* p){return dynamic_cast<T*>(p);}
struct Interaction {
    Web::PageClient& m_view;bool m_busy=false,m_enabled=true;
    GC::Ptr<Web::DOM::Node> m_editor;AluminosInteractionSession m_session{};
    Text m_preedit,m_anchor_value;u32 m_anchor_start=0,m_anchor_end=0;
    std::vector<int> m_undo,m_redo;
    explicit Interaction(Web::PageClient& view):m_view(view){}
    Web::HTML::FormAssociatedTextControlElement* control(){return as_if<Web::HTML::FormAssociatedTextControlElement>(m_editor.ptr());}
    static bool same(AluminosInteractionSession a,AluminosInteractionSession b){return a.client==b.client&&a.generation==b.generation;}
    static void release(AluminosInteractionEdits e){if(e.release)e.release(e.owner);}
    static bool valid(AluminosInteractionEdits const& e){return e.count<=std::numeric_limits<ptrdiff_t>::max()/sizeof(AluminosInteractionEdit)&&(!e.count||(e.edits&&e.release));}
    u32 apply(AluminosInteractionResult result){auto status=result.status;release(result.edits);return status;}
    u32 snapshot(AluminosInteractionFrontendState&){std::abort();}
    u32 clipboard(u32){std::abort();}u32 history(bool){std::abort();}
#include "interaction-methods.inc"
};
struct View:Web::PageClient {Interaction interaction{*this};u32 interaction_cancel(){return interaction.run(Interaction::Cancel);}};
static View* target;
View* find(u64 id){return id==3?target:nullptr;}
std::unordered_set<u64> pending_keys;
std::vector<Web::MouseEvent> accepted;
u32 enqueue(u64,Web::MouseEvent event){accepted.push_back(event);return 0;}
#include "pointer-method.inc"
extern "C" void test_interaction_initialize();
void release(AluminosInteractionEdits e){if(e.release)e.release(e.owner);}
AluminosInteractionSession acquire(u64 client){auto r=aluminos_browser_v1_interaction_focus(1,client);assert(r.status==0&&r.has_session);release(r.cancelled);return r.session;}
u32 pointer(u32 kind){return aluminos_shell_v1_pointer(3,kind,10,10,kind<2?1:0,kind==0?1:0,0,0,0);}
int main(){
    test_interaction_initialize();View view;target=&view;
    Web::DOM::Document doc{&view.own_page};view.own_page.navigable.doc=&doc;
    Web::HTML::FormAssociatedTextControlElement editor;editor.doc=&doc;editor.identity=101;doc.focus=&editor;
    auto& state=view.interaction;state.m_editor=&editor;state.m_session=acquire(editor.identity);
    const auto stale=state.m_session;
    auto other=acquire(202);
    auto preedit=aluminos_browser_v1_interaction_key(other,{ALUMINOS_INTERACTION_KEY_DEAD_ACUTE,0,1,0});
    assert(preedit.status==0);release(preedit.edits);
    // The actual ingress admits unpressed move/up while strict cancellation
    // rejects every stale down, with no implicit authority reacquisition.
    for(int i=0;i<2;i++){
        assert(pointer(2)==0);assert(pointer(0)==ALUMINOS_INTERACTION_STALE_SESSION);assert(pointer(1)==0);
    }
    assert(accepted.size()==4);
    assert(state.run(Interaction::Key,{ALUMINOS_INTERACTION_KEY_US,'a',1,0})==ALUMINOS_INTERACTION_STALE_SESSION);
    assert(aluminos_browser_v1_interaction_is_current(other)==1);
    // Busy activation cannot mutate service ownership or admit an edge.
    view.queue.count=1;assert(state.set_window_focus(true)==ALUMINOS_INTERACTION_BUSY);
    assert(aluminos_browser_v1_interaction_is_current(other)==1);view.queue.count=0;
    // Genuine owner activation obtains a fresh token using the public service,
    // including cancellation owned by the formerly focused OTHER client.
    assert(state.set_window_focus(true)==0);
    assert(aluminos_browser_v1_interaction_is_current(state.m_session)==1);
    assert(state.m_session.client==editor.identity&&state.m_session.generation!=stale.generation);
    assert(aluminos_browser_v1_interaction_is_current(other)==0);
    auto stale_edit=aluminos_browser_v1_interaction_commit(stale);assert(stale_edit.status==ALUMINOS_INTERACTION_STALE_SESSION);release(stale_edit.edits);
    auto before=accepted.size();assert(pointer(0)==0&&pointer(1)==0);
    assert(accepted.size()==before+2&&accepted[before].type==Web::MouseEvent::Type::MouseDown
        &&accepted.back().type==Web::MouseEvent::Type::MouseUp);
    // A stale detached editor retires locally without blurring another client.
    other=acquire(303);editor.connected=false;
    before=accepted.size();assert(pointer(0)==0&&accepted.size()==before+1);assert(state.m_editor.ptr()==nullptr);
    assert(aluminos_browser_v1_interaction_is_current(other)==1);
    // Connected foreign/retired document nodes never acquire native authority.
    editor.connected=true;Web::PageClient foreign;Web::DOM::Document retired{&foreign.own_page};editor.doc=&retired;
    assert(state.set_window_focus(true)==0&&state.m_editor.ptr()==nullptr);
    assert(aluminos_browser_v1_interaction_is_current(other)==1);
    editor.doc=&doc;doc.active=false;
    assert(state.set_window_focus(true)==0&&state.m_editor.ptr()==nullptr);
    assert(aluminos_browser_v1_interaction_is_current(other)==1);
    doc.active=true;view.open=false;
    assert(state.set_window_focus(true)==0&&state.m_editor.ptr()==nullptr);
    assert(aluminos_browser_v1_interaction_is_current(other)==1);view.open=true;
    // Pending key transaction remains an absolute pre-adoption gate.
    pending_keys.insert(3);auto count=accepted.size();assert(pointer(0)==ALUMINOS_INTERACTION_BUSY&&accepted.size()==count);
    pending_keys.clear();
    std::cout<<"PASS actual interaction activation and pointer ingress with real public service\n";
}
