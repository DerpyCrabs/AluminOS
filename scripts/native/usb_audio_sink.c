/* Clocked, private PipeWire sink probe. stdin is interleaved 48 kHz S16 stereo.
 * All callbacks use the main loop; no logging/allocation occurs in process(). */
#include <pipewire/pipewire.h>
#include <spa/param/audio/format-utils.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#define CAP (1024*1024)
#define EVENTS 4096
struct event { uint64_t ticks; int64_t now; uint32_t num,denom,requested,provided; };
struct state {
    struct pw_main_loop *loop;struct pw_stream *stream;
    unsigned char input[CAP];size_t received,consumed;
    struct event events[EVENTS];unsigned count,shortages;
    bool active,eof,draining,finished,failed;struct spa_source *source;
};
static void fail(struct state *s) {s->failed=true;pw_main_loop_quit(s->loop);}
static void on_state(void *data,enum pw_stream_state old,enum pw_stream_state next,const char *error) {
    (void)old;(void)error;if(next==PW_STREAM_STATE_ERROR)fail(data);
}
static void drained(void *data) {struct state *s=data;s->finished=true;pw_main_loop_quit(s->loop);}
static void process(void *data) {
    struct state *s=data;if(s->draining)return;
    struct pw_buffer *b=pw_stream_dequeue_buffer(s->stream);if(!b){fail(s);return;}
    struct spa_data *out=&b->buffer->datas[0];
    if(!out->data || !out->chunk || s->count==EVENTS){fail(s);return;}
    uint32_t frames=out->maxsize/4;if(b->requested && b->requested<frames)frames=b->requested;
    uint32_t available=(s->received-s->consumed)/4;
    uint32_t take=available<frames?available:frames;
    struct pw_time time={0};if(pw_stream_get_time_n(s->stream,&time,sizeof(time))<0){fail(s);return;}
    s->events[s->count++]=(struct event){time.ticks,time.now,time.rate.num,time.rate.denom,frames,take};
    memcpy(out->data,s->input+s->consumed,take*4);s->consumed+=take*4;
    memset((unsigned char*)out->data+take*4,0,(frames-take)*4);
    if(take<frames && !s->eof)s->shortages++;
    out->chunk->offset=0;out->chunk->stride=4;out->chunk->size=frames*4;b->size=frames;
    if(pw_stream_queue_buffer(s->stream,b)<0){fail(s);return;}
    if(s->eof && s->consumed==s->received){s->draining=true;if(pw_stream_flush(s->stream,true)<0)fail(s);}
}
static void input_ready(void *data,int fd,uint32_t mask) {
    (void)mask;struct state *s=data;
    while(!s->eof) {
        if(s->received==CAP){fail(s);return;}
        ssize_t n=read(fd,s->input+s->received,CAP-s->received);
        if(n>0){s->received+=(size_t)n;continue;}
        if(n==0){s->eof=true;pw_loop_update_io(pw_main_loop_get_loop(s->loop),s->source,0);break;}
        if(errno==EINTR)continue;
        if(errno==EAGAIN)break;
        fail(s);return;
    }
    if(s->eof && (s->received%4 || !s->received)){fail(s);return;}
    /* Fixed 200 ms admission buffer; never delay playback until whole EOF. */
    if(!s->active && (s->received>=9600*4 || s->eof)) {
        s->active=true;if(pw_stream_set_active(s->stream,true)<0)fail(s);
    }
}
static const struct pw_stream_events callbacks={PW_VERSION_STREAM_EVENTS,.state_changed=on_state,.process=process,.drained=drained};
int main(int argc,char **argv) {
    if(argc!=2){fprintf(stderr,"usage: usb_audio_sink report.json\n");return 2;}
    const char *report=argv[1];pw_init(NULL,NULL);
    struct state *s=calloc(1,sizeof(*s));if(!s)return 2;
    s->loop=pw_main_loop_new(NULL);if(!s->loop)return 2;
    struct pw_context *context=pw_context_new(pw_main_loop_get_loop(s->loop),NULL,0);
    struct pw_core *core=pw_context_connect(context,NULL,0);if(!core)return 2;
    char name[96];snprintf(name,sizeof(name),"aluminos-usb-continuity-%ld",(long)getpid());
    struct pw_properties *properties=pw_properties_new("factory.name","support.null-audio-sink",
        "node.name",name,"media.class","Audio/Sink","audio.position","[ FL FR ]",NULL);
    struct pw_proxy *sink=pw_core_create_object(core,"adapter",PW_TYPE_INTERFACE_Node,PW_VERSION_NODE,&properties->dict,0);
    pw_properties_free(properties);if(!sink)return 2;
    s->stream=pw_stream_new(core,"AluminOS USB continuity",pw_properties_new(
        PW_KEY_MEDIA_TYPE,"Audio",PW_KEY_MEDIA_CATEGORY,"Playback",PW_KEY_MEDIA_ROLE,"Test",
        PW_KEY_TARGET_OBJECT,name,PW_KEY_NODE_LATENCY,"480/48000",NULL));
    struct spa_hook listener;pw_stream_add_listener(s->stream,&listener,&callbacks,s);
    uint8_t storage[1024];struct spa_pod_builder builder=SPA_POD_BUILDER_INIT(storage,sizeof(storage));
    struct spa_audio_info_raw info=SPA_AUDIO_INFO_RAW_INIT(.format=SPA_AUDIO_FORMAT_S16_LE,.rate=48000,.channels=2,
        .position={SPA_AUDIO_CHANNEL_FL,SPA_AUDIO_CHANNEL_FR});
    const struct spa_pod *param=spa_format_audio_raw_build(&builder,SPA_PARAM_EnumFormat,&info);
    int flags=fcntl(STDIN_FILENO,F_GETFL);if(flags<0 || fcntl(STDIN_FILENO,F_SETFL,flags|O_NONBLOCK)<0)return 2;
    s->source=pw_loop_add_io(pw_main_loop_get_loop(s->loop),STDIN_FILENO,SPA_IO_IN|SPA_IO_HUP,false,input_ready,s);
    if(pw_stream_connect(s->stream,PW_DIRECTION_OUTPUT,PW_ID_ANY,PW_STREAM_FLAG_AUTOCONNECT|PW_STREAM_FLAG_MAP_BUFFERS|PW_STREAM_FLAG_INACTIVE,&param,1)<0)return 2;
    pw_main_loop_run(s->loop);
    FILE *f=fopen(report,"w");if(!f)return 2;
    fprintf(f,"{\"failed\":%s,\"received\":%zu,\"consumed\":%zu,\"shortages\":%u,\"drained\":%s,\"events\":[",s->failed?"true":"false",s->received,s->consumed,s->shortages,s->finished?"true":"false");
    for(unsigned i=0;i<s->count;i++){struct event *e=&s->events[i];fprintf(f,"%s{\"ticks\":%"PRIu64",\"now\":%"PRId64",\"num\":%u,\"denom\":%u,\"requested\":%u,\"provided\":%u}",i?",":"",e->ticks,e->now,e->num,e->denom,e->requested,e->provided);}
    fputs("]}\n",f);fclose(f);
    bool failed=s->failed;pw_loop_destroy_source(pw_main_loop_get_loop(s->loop),s->source);
    pw_stream_destroy(s->stream);pw_proxy_destroy(sink);pw_core_disconnect(core);pw_context_destroy(context);pw_main_loop_destroy(s->loop);free(s);pw_deinit();return failed?1:0;
}
