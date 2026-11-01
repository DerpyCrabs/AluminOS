#include "ports.h"
#include <string>
extern "C" void ak_verification_failed(char const*s){fprintf(stderr,"VERIFY %s\n",s);abort();}
extern "C" void ak_assertion_failed(char const*s){ak_verification_failed(s);}
extern "C" bool ak_colorize_output(){return false;}
extern "C" void ak_trap(){abort();}
namespace AK{void vout(FILE*,StringView,TypeErasedFormatParams&,bool){}void StandardFormatter::parse(TypeErasedFormatParams&,FormatParser&){}ErrorOr<void>Formatter<Error>::format(FormatBuilder&,Error const&){return{};}}
namespace GC{unsigned calls=0;bool Cell::must_survive_garbage_collection()const{++calls;return survive;}}
using namespace GC;
// Allocation happens below the future collector stack frame. The collecting
// caller receives only Heap*, never a Cell* (except the explicit caller tests).
__attribute__((noinline)) Heap*make_heap(int mode){
    auto*h=new Heap;unsigned count=mode>=4?3:1;
    for(unsigned i=0;i<count;++i){void*memory=nullptr;assert(posix_memalign(&memory,HeapBlock::BLOCK_SIZE,HeapBlock::BLOCK_SIZE)==0);auto*b=new(memory)HeapBlock;b->enumerate=mode!=1;auto*c=new(b->cell(0))Cell;c->survive=mode==3||(mode==5&&i==1);h->m_all_cell_allocators.append(Allocator{b});}
    return h;
}
__attribute__((noinline)) bool check(Heap&h,HashMap<Cell*,HeapRoot>const&roots,HashTable<HeapBlock*>const&blocks,int mode){
    bool correct=blocks.size()==h.m_all_cell_allocators.size();unsigned wanted=0;
    for(unsigned i=0;i<h.m_all_cell_allocators.size();++i){auto*c=h.m_all_cell_allocators[i].block->cell(0);auto origin=roots.get(c);bool expected=mode==3||(mode==2&&i==0)||(mode==5&&i==1)||(mode==6&&i==2);wanted+=expected;correct&=origin.has_value()==expected;printf("cell=%u root=%d expected=%d origin=%d\n",i,origin.has_value(),expected,origin.has_value()?int(origin->type):-1);}
    printf("roots=%zu wanted=%u blocks=%zu enum_calls=%u\n",roots.size(),wanted,blocks.size(),calls);return correct&&roots.size()==wanted;
}
__attribute__((noinline)) bool gather(Heap&h,int mode){HashMap<Cell*,HeapRoot>roots;HashTable<HeapBlock*>blocks;h.gather_roots(roots,blocks);return check(h,roots,blocks,mode);}
__attribute__((noinline)) bool caller(Heap&h,int mode){Cell*volatile live=h.m_all_cell_allocators[mode==6?2:0].block->cell(0);bool result=gather(h,mode);asm volatile(""::"m"(live):"memory");return result;}
int main(int argc,char**argv){std::string name=argv[1];int mode=name=="inactive"?0:name=="no-enumeration"?1:name=="caller"?2:name=="must-survive"?3:name=="multiple"?4:name=="mixed"?5:6;Heap*h=make_heap(mode);return(mode==2||mode==6?caller(*h,mode):gather(*h,mode))?0:1;}
