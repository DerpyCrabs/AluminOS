#include "ports.cpp"
#include "method.inc"
int main(int argc,char** argv){
 String mode=argv[1];Data red{1},blue{2},green{3};ImageRequest a(&red),b(&blue),c(&green);a.data=&red;HTMLImageElement e;e.m_current_request=&a;e.m_pending_request=&b;e.add_callbacks_to_image_request(&b,false,"B","A");
 if(mode=="late-success"){b.ok();e.m_pending_request=&c;batching_dispatcher().drain();assert(e.events.empty());assert(c.data==nullptr);assert(e.m_load_event_delayer.clears==0);}
 if(mode=="late-error"){e.m_pending_request=&c;b.fail();assert(e.events.empty());assert(a.data==&red);assert(e.m_pending_request==&c);assert(e.m_load_event_delayer.clears==0);}
 if(mode=="current-success"){e.m_pending_request=nullptr;e.m_current_request=&b;b.ok();batching_dispatcher().drain();assert(b.data==&blue);assert(e.events.size()==1);}
 if(mode=="pending-success"){b.ok();batching_dispatcher().drain();assert(e.m_current_request==&b&&b.data==&blue&&!e.m_pending_request);assert(e.events.size()==1);}
 if(mode=="pending-error"){b.fail();assert(e.m_current_request==&b&&!e.m_pending_request);assert(b.s==ImageRequest::State::Broken);assert(e.events.size()==1&&e.events[0]=="error");}
 puts("PASS");
}
