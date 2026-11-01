#include <cassert>
#include <functional>
#include <vector>
#include <string>
#include <cstdio>
#include <memory>

using String=std::string;
#define VERIFY assert
namespace GC { template<class T> using Ref=T*; template<class F> auto create_function(int,F f){return f;} }
struct Data { int pixel; bool is_animated(){return false;} int frame_count(){return 1;} int frame_duration(int){return 0;} };
struct Shared {Data* data; Data* image_data(){return data;} };
struct ImageRequest { enum class State{Unavailable,CompletelyAvailable,Broken}; State s=State::Unavailable; Data* data=nullptr; Shared shared; std::function<void()> ok,fail; explicit ImageRequest(Data* d):shared{d}{} Shared* shared_resource_request(){return &shared;} void set_image_data(Data* d){data=d;} void set_state(State n){s=n;} void prepare_for_presentation(auto&){} void add_callbacks(std::function<void()> a,std::function<void()> b){ok=a;fail=b;} };
void abort_the_image_request(int,ImageRequest* r){if(r)r->set_image_data(nullptr);}
struct Dispatcher {std::vector<std::function<void()>> q;void enqueue(std::function<void()> f){q.push_back(f);} void drain(){auto all=std::move(q);q.clear();for(auto& f:all)f();}};
Dispatcher& batching_dispatcher(){static Dispatcher d;return d;}
namespace DOM {enum class SetNeedsLayoutReason{HTMLImageElementUpdateTheImageData};struct Event{static std::string create(int,std::string s){return s;}};}
namespace HTML {struct EventNames {static inline String load="load",error="error";};}
struct ListOfAvailableImages {struct Key{String url;int mode,origin;};void add(Key,Data&,bool){}};
struct Document {ListOfAvailableImages images;int origin(){return 0;} ListOfAvailableImages& list_of_available_images(){return images;}};
struct Layout {void set_needs_layout_update(DOM::SetNeedsLayoutReason){}};
struct Realm{int heap(){return 0;} operator int(){return 0;}};
struct Timer{void set_interval(int){}void start(){}};
struct Delayer{int clears=0;void clear(){++clears;}};
struct HTMLImageElement { ImageRequest *m_current_request=nullptr,*m_pending_request=nullptr;int m_cors_setting=0,m_current_frame_index=0;Timer timer;Timer* m_animation_timer=&timer;Delayer m_load_event_delayer;Document doc;Realm r;std::vector<String> events;Realm& realm(){return r;}Document& document(){return doc;}void set_needs_style_update(bool){} Layout* layout_node(){return nullptr;}void dispatch_event(String s){events.push_back(s);}void upgrade_pending_request_to_current_request(){assert(m_pending_request);m_current_request=m_pending_request;m_pending_request=nullptr;}void add_callbacks_to_image_request(GC::Ref<ImageRequest>,bool,String const&,String const&);};
