// Controlled, callback-free host fixture. Production fragments replace markers.
// No GC/allocation/DOM-layout behavior is claimed by these stack-backed doubles.
using u32=unsigned;using FlyString=const char*;
enum class TraversalDecision{Continue,Break};enum class IterationDecision{Continue,Break};enum class StyleInvalidationReason{NodeRemove,DidLoseFocus};enum class SetNeedsLayoutTreeUpdateReason{NodeRemove};namespace JS{using Value=int;}
#define VERIFY(x) do{if(!(x))__builtin_trap();}while(0)
#define MUST(x) (x)
namespace GC{template<class T>struct Ptr{T*p{};Ptr()=default;Ptr(decltype(nullptr)){};Ptr(T*v):p(v){};Ptr(T&v):p(&v){};template<class U>Ptr(Ptr<U>v):p(v.p){};operator T*()const{return p;}T*operator->()const{return p;}T&operator*()const{return *p;}T*ptr()const{return p;}explicit operator bool()const{return p;}bool operator==(Ptr const&o)const{return p==o.p;}bool operator==(T*q)const{return p==q;}bool operator==(decltype(nullptr))const{return !p;}};template<class T>using Root=Ptr<T>;template<class T>Ptr<T>make_root(T&v){return &v;}}
template<class T>T&& move(T&t){return static_cast<T&&>(t);}
template<class T>struct Vector{T v[16];unsigned count{};Vector()=default;Vector(int){}bool is_empty()const{return !count;}T&last(){return v[count-1];}void append(T t){v[count++]=t;}T take_last(){return v[--count];}T*begin(){return v;}T*end(){return v+count;}struct Reverse{Vector&v;struct It{Vector&v;int i;T&operator*(){return v.v[i];}void operator++(){--i;}bool operator!=(It const&o){return i!=o.i;}};It begin(){return {v,int(v.count)-1};}It end(){return {v,-1};}};Reverse in_reverse(){return {*this};}};
namespace GC{template<class T>using RootVector=Vector<T>;}
namespace DOM{using ::StyleInvalidationReason;struct Node;struct Document;struct NodeIterator{void run_pre_removing_steps(Node&){}};struct Event{FlyString name;struct Init{bool bubbles=false;};static Event create(int&,FlyString n,Init){return {n};}struct Invocation{GC::Ptr<Node>invocation_target;};struct Path{Invocation value;Invocation const&first()const{return value;}};Path p;FlyString type()const{return name;}bool composed()const{return true;}Path const&path()const{return p;}};using EventTarget=Node;}
enum class FocusTrigger{Other};enum class EventResult{Dropped,Accepted,Cancelled};
namespace UIEvents{using KeyCode=int;struct KeyboardEvent{static DOM::Event create_from_platform_event(int&,FlyString n,int,u32,u32,bool){return {n};}};}
namespace HTML{struct Window;struct Navigable;namespace EventNames{constexpr FlyString load="load";constexpr FlyString change="change";}}
static unsigned window_keys,change_events,blur_events;static void(*change_callback)();
namespace DOM{
struct Node{Document*d{};
 Node*shadow_host{};Node*kids[8]{};unsigned kidcount{};void*m_layout_node=(void*)1;void*m_paintable=(void*)1;
 struct Registered{struct Options{bool subtree=false;};Registered*operator->(){return this;}Options options(){return {};}int observer(){return 0;}};
 Vector<Registered>*m_registered_observer_list=nullptr;
 bool is_shadow_including_descendant_of(Node const&)const;bool is_shadow_including_inclusive_descendant_of(Node const&)const;bool is_descendant_of(Node const&o)const{for(auto*p=up;p;p=p->up)if(p==&o)return true;return false;}
 void remove(bool);virtual void removed_from(Node*,Node&);
 void attach(Node&n){kids[kidcount++]=&n;n.up=this;n.d=d;}
 void remove_child_impl(Node&n){for(unsigned i=0;i<kidcount;++i)if(kids[i]==&n){for(unsigned j=i+1;j<kidcount;++j)kids[j-1]=kids[j];--kidcount;break;}n.up=nullptr;}
 void live_range_pre_remove(){};Node*previous_sibling(){return nullptr;}Node*next_sibling(){return nullptr;}
 bool is_connected()const{return kind==1||(up&&up->is_connected())||(shadow_host&&shadow_host->is_connected());}bool is_element()const{return kind==3;}bool is_shadow_root()const{return kind==5;}
 Node&root(){return up?up->root():*this;}Node const&root()const{return up?up->root():*this;}void invalidate_style(StyleInvalidationReason){}void*layout_node(){return m_layout_node;}void set_needs_layout_tree_update(bool,SetNeedsLayoutTreeUpdateReason){}
 template<class T,class F>void for_each_in_inclusive_subtree_of_type(F&&){}
 template<class F>void for_each_shadow_including_descendant(F&&f){for(unsigned i=0;i<kidcount;++i){f(*kids[i]);kids[i]->for_each_shadow_including_descendant(f);}}
 void add_registered_observer(int){};struct Empty{};struct OneNode{Node&item;};void queue_tree_mutation_record(Empty,OneNode,Node*,Node*){};void children_changed(decltype(nullptr)){}
 bool is_custom()const{return false;}template<class T>void enqueue_a_custom_element_callback_reaction(int,T&&){}struct VM{int heap(){return 0;}};VM vm(){return {};}
Node*up{};bool tab=false;int kind=0;int&realm();Document&document(){return *d;}virtual EventTarget*get_parent(Event const&);Node*parent(){return up;}bool is_document()const{return kind==1;}virtual bool is_focusable()const{return false;}virtual void did_lose_focus(){}virtual void did_receive_focus(){}bool is_inert()const{return false;}HTML::Navigable*navigable(){return nullptr;}bool dispatch_event(Event const&e){if(e.name[0]=='c'){++change_events;if(change_callback)change_callback();}if(e.name[0]=='b')++blur_events;Node*p=this;while(p){if(p->kind==2&&e.name[0]=='k')++window_keys;p=p->get_parent(e);}return true;}};
struct Element:Node{Element(){kind=3;}void maybe_invalidate_ordinals_for_list_owner(Element*){};const char*get_attribute_value(int)const{return tab?"0":"";}bool is_focusable()const override;};
struct Document:Node{GC::Ptr<Node>focused;Element body_node;HTML::Window*m_window{};int r{};Document(){d=this;kind=1;body_node.d=this;body_node.up=this;kids[kidcount++]=&body_node;}GC::Ptr<Node>focused_area(){return focused;}void set_focused_area(GC::Ptr<Node>p){focused=p;}bool is_fully_active(){return true;}int&realm(){return r;}Node*body(){return body_node.up?&body_node:nullptr;}Node&root(){return *this;}HTML::Navigable*navigable(){return nullptr;}HTML::Navigable*browsing_context();void set_last_focus_trigger(FocusTrigger){};template<class F>void for_each_node_iterator(F&&){}void bump_dom_tree_version(){};EventTarget*get_parent(Event const&)override;};
int&Node::realm(){return d->r;}
}
namespace HTML{namespace CustomElementReactionNames{constexpr int disconnectedCallback=1;}struct HTMLSlotElement:DOM::Element{Vector<int>assigned_nodes_internal(){return {};}};
struct Navigation{bool focus_changed=false;void set_focus_changed_during_ongoing_navigation(bool v){focus_changed=v;}};
struct Window:DOM::Node{Navigation nav;Window(){kind=2;}Navigation*navigation(){return &nav;}DOM::EventTarget*get_parent(DOM::Event const&)override{return nullptr;}};
struct Navigable{DOM::Document*doc{};DOM::Document*active_document(){return doc;}Navigable*parent(){return nullptr;}DOM::Node*container(){return nullptr;}Navigable*top_level_traversable(){return this;}GC::Ptr<DOM::Node>currently_focused_area(){return doc->focused;}};
struct HTMLInputElement:DOM::Element{enum class TypeAttributeState{Hidden,Text,Email,Password,Search,Telephone,URL,Checkbox,RadioButton};TypeAttributeState m_type=TypeAttributeState::Text;bool is_enabled=true,m_has_uncommitted_changes=true;struct TextNode{void invalidate_style(StyleInvalidationReason){}};TextNode*m_text_node=nullptr,*m_placeholder_text_node=nullptr;bool enabled()const{return is_enabled;}TypeAttributeState type_state(){return m_type;}bool is_focusable()const override;void did_lose_focus()override;void commit_pending_changes();};
struct NavigableContainer:DOM::Node{Navigable*content_navigable(){return nullptr;}};
}
HTML::Navigable*DOM::Document::browsing_context(){static HTML::Navigable nav;nav.doc=this;return &nav;}
namespace DOM{struct ShadowRoot:Node{ShadowRoot(){kind=5;}Node*host()const{return shadow_host;}EventTarget*get_parent(Event const&)override;void unregister_slot(HTML::HTMLSlotElement&){};};struct TransientRegisteredObserver{static int create(int,Node::Registered::Options,Node::Registered&){return 0;}};}
template<class T>bool is(DOM::Node const&){return false;}template<>bool is<DOM::Element>(DOM::Node const&n){return n.kind==3;}template<>bool is<DOM::ShadowRoot>(DOM::Node const&n){return n.kind==5;}template<>bool is<DOM::Document>(DOM::Node const&n){return n.kind==1;}
template<class T>T&as(DOM::Node&n){return static_cast<T&>(n);}template<class T>T const&as(DOM::Node const&n){return static_cast<T const&>(n);}template<class T>T*as_if(DOM::Node&n){return is<T>(n)?static_cast<T*>(&n):nullptr;}
template<class T>T*as_if(DOM::Node*n){return n?as_if<T>(*n):nullptr;}
void assign_slottables(DOM::Node&){}void signal_a_slot_change(HTML::HTMLSlotElement&){}void assign_slottables_for_a_tree(DOM::Node&){}
DOM::Node&relevant_global_object(DOM::Node&n){return *n.document().m_window;}
GC::Ptr<DOM::Node>assigned_slot_for_node(DOM::Node&){return nullptr;}
/* NODE_PARENT */
/* NODE_REMOVED */
/* DOCUMENT_PARENT */
using HTML::NavigableContainer;using HTML::Window;
namespace HTML{namespace AttributeNames{constexpr int tabindex=1;}struct Integer{bool valid;bool has_value()const{return valid;}};Integer parse_integer(const char*s){return {s[0]!=0};}}
/* ELEMENT_FOCUSABLE */
/* FOCUS_CHAIN */
static void run_focus_update_steps(Vector<GC::Root<DOM::Node>>old_chain,Vector<GC::Root<DOM::Node>>new_chain,DOM::Node*){
/* COMMON_CHAIN */
 for(auto&entry:new_chain.in_reverse()){
/* DESIGNATE */
 }
}
/* FOCUSING */
struct EventHandler{static EventResult fire_keyboard_event(FlyString const&,HTML::Navigable&,UIEvents::KeyCode,u32,u32,bool);};
/* KEY_DISPATCH */
static void key(DOM::Document&doc){HTML::Navigable nav{&doc};EventHandler::fire_keyboard_event("keydown",nav,0,0,0,false);}
// show_modal/close target-save semantics are separately executed in
// reopen_modal_contract.py. Here the actual focusing/key/parent fragments
// determine whether restoring an existing or removed prior target reaches Window.
int main(){DOM::Document doc;HTML::Window window;doc.m_window=&window;DOM::Element row,input;row.d=input.d=&doc;row.up=input.up=&doc.body_node;row.tab=input.tab=true;doc.focused=&input;
run_focusing_steps(&row,nullptr,FocusTrigger::Other);if(doc.focused.ptr()!=&row)return 10;key(doc);if(window_keys!=1)return 11;
doc.focused=&input;row.up=nullptr;run_focusing_steps(&row,nullptr,FocusTrigger::Other);if(doc.focused.ptr()!=&row)return 12;window_keys=0;key(doc);if(window_keys!=0)return 13;
// Viewport focus is the existing healthy dispatch fallback; no rescue is sent.
doc.set_focused_area(nullptr);key(doc);if(window_keys!=1)return 14;return 0;}
