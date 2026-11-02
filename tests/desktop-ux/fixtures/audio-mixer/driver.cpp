#include <algorithm>
#include <cassert>
#include <cstdint>
#include <deque>
#include <map>
#include <span>
#include <vector>
using i64=int64_t;
using std::min;using std::max;using std::move;
#define VERIFY(x) assert(x)
template<class T>struct Span:std::span<T>{
    using std::span<T>::span;
    void fill(T value){std::fill(this->begin(),this->end(),value);}
    std::span<T const> trim(size_t size){return {this->data(),size};}
};
template<class T>using ReadonlySpan=std::span<T const>;
struct Specification {
    int channels=2;
    bool is_valid(){return channels>0;}
    size_t channel_count(){return channels;}
    bool operator==(Specification const&)const=default;
};
struct Block {
    i64 start=0;std::vector<float> samples;
    bool is_empty(){return samples.empty();}
    size_t sample_count(){return samples.size()/2;}
    Specification sample_specification(){return {};}
    i64 timestamp_in_samples(){return start;}
    size_t data_count(){return samples.size();}
    auto& data(){return samples;}
    void clear(){samples.clear();}
};
struct Provider {
    std::deque<Block> blocks;
    Block retrieve_block(){if(blocks.empty())return {};auto b=move(blocks.front());blocks.pop_front();return b;}
    void add(i64 timestamp,size_t frames,float value){blocks.push_back({timestamp,std::vector<float>(frames*2,value)});}
};
namespace Threading {struct MutexLocker {explicit MutexLocker(int&){}~MutexLocker(){}};}
struct Counter {i64 value=0;i64 load(){return value;}void operator+=(i64 n){value+=n;}};
struct AudioMixingSink {
    Specification m_sample_specification;int m_mutex=0;Counter m_next_sample_to_write;
    struct Track {Provider* provider;Block current_block;};
    std::map<int,Track> m_track_mixing_datas;
    ReadonlySpan<float> write_audio_data_to_playback_stream(Span<float>);
    void attach(int id,Provider& p){m_track_mixing_datas.emplace(id,Track{&p,{}});}
};
#include "mixer.inc"
int main(){
    float data[960];Span<float> buffer(data,960);
    AudioMixingSink empty;assert(empty.write_audio_data_to_playback_stream(buffer).empty());assert(empty.m_next_sample_to_write.value==0);
    Provider p;p.add(0,120,1);p.add(120,360,2);
    AudioMixingSink sink;sink.attach(1,p);
    auto out=sink.write_audio_data_to_playback_stream(buffer);assert(out.size()==960);
    assert(out[0]==1&&out[239]==1&&out[240]==2&&out[959]==2);
    assert(sink.write_audio_data_to_playback_stream(buffer).empty());assert(sink.m_next_sample_to_write.value==480);
    // An empty provider freezes the source clock; later decoding resumes exactly.
    p.add(480,120,3);out=sink.write_audio_data_to_playback_stream(buffer);
    assert(out.size()==240&&out[239]==3);assert(sink.m_next_sample_to_write.value==600);
    assert(sink.write_audio_data_to_playback_stream(buffer).empty());
    Provider silent;silent.add(0,480,0);AudioMixingSink quiet;quiet.attach(1,silent);
    out=quiet.write_audio_data_to_playback_stream(buffer);assert(out.size()==960&&out[0]==0);assert(quiet.m_next_sample_to_write.value==480);
    Provider future;future.add(960,480,4);AudioMixingSink gap;gap.attach(1,future);
    for(int i=0;i<2;++i){out=gap.write_audio_data_to_playback_stream(buffer);assert(out.size()==960);for(auto sample:out)assert(sample==0);}
    out=gap.write_audio_data_to_playback_stream(buffer);assert(out.size()==960&&out[959]==4);
    assert(gap.write_audio_data_to_playback_stream(buffer).empty());assert(gap.m_next_sample_to_write.value==1440);
    Provider short_track,long_track;short_track.add(0,160,2);long_track.add(0,480,1);
    AudioMixingSink mixed;mixed.attach(1,short_track);mixed.attach(2,long_track);
    out=mixed.write_audio_data_to_playback_stream(buffer);assert(out.size()==960&&out[319]==3&&out[320]==1&&out[959]==1);
    assert(mixed.write_audio_data_to_playback_stream(buffer).empty());
}
