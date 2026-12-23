/* SPDX-License-Identifier: MIT */
/* Tide Runner. Two rows of obstacles, fixed-step physics and a GPU seascape. */
/* GLSL vert sea_vert
#version 450
void main() {
    gl_Position=vec4(vec2((gl_VertexIndex<<1)&2,gl_VertexIndex&2)*2-1,0,1);
}
*/
/* GLSL frag sea_frag
#version 450
layout(push_constant) uniform Scene {
    vec4 pose, mode;
    uvec4 data[6];
} s;
layout(location=0) out vec4 pixel;
const float horizon=154.;
const vec3 foam=vec3(.73,1.,.98), navy=vec3(.045,.065,.17);
const vec3 sun=vec3(1.,.92,.56), gold=vec3(1.,.75,.15), pink=vec3(1.,.22,.42);
float noise2d(vec2 p) {
    vec3 a=fract(p.xyx*vec3(.1031,.103,.0973));
    a+=dot(a,a.yzx+33.33);
    return fract((a.x+a.y)*a.z);
}
vec3 sky(vec2 p,float t) {
    float x=p.x,y=p.y,h=y/horizon;
    vec3 c=mix(vec3(.12,.10,.32),vec3(.76,.27,.54),smoothstep(.0,.84,h));
    c=mix(c,vec3(1.,.57,.35),smoothstep(.46,1.,h));
    float d=length(p-vec2(384,117));
    c+=vec3(.26,.22,.07)*exp(-d*.009);
    if (d<69. && (y<98. || mod(y,9.)>1.+(y-98.)*.07))
        c=mix(vec3(1.,.96,.68),vec3(1.,.39,.24),smoothstep(66.,161.,y));
    if (noise2d(p)>.9978 && h<.51 && d>74.) c+=.38+.18*sin(2.*t+x);
    float band=floor(y/3.);
    if (h>.46 && noise2d(vec2(floor((x+t*4.)/96.+noise2d(vec2(band))),band))>.86)
        c+=vec3(.12,.08,.04);
    float side=abs(x-384.)/384.;
    float high=161.-side*(65.+16.*sin(x*.037)+10.*sin(x*.078))+2.*sin(x*.23);
    if (y>high) c=mix(vec3(.49,.23,.47),vec3(.70,.33,.50),h);
    float low=162.-side*side*(52.+11.*cos(x*.055)+8.*sin(x*.104));
    if (y>low) c=mix(vec3(.14,.10,.30),vec3(.32,.16,.37),h);
    if (y>153.) c=sun;
    return c;
}
vec3 ocean(vec2 p,float dist,float t) {
    float z=(p.y-horizon)/188.;
    float lane=(p.x-384.)/(z+.035);
    float depth=385./(z+.07)+dist*145.;
    vec2 cell=vec2(lane/39.,depth/4.);
    float n=noise2d(floor(cell));
    float wave=sin(t*1.6+cell.y*.19+lane*.007);
    vec3 c=mix(vec3(.13,.74,.78),vec3(.025,.16,.39),smoothstep(.0,1.52,z));
    c+=vec3(.01,.08,.095)*(wave+n*1.4);
    float shine=abs(p.x-384.+22.*wave);
    c=mix(c,vec3(1.,.45,.42),.6*exp(-shine/135.-z*2.7));
    if (shine<59.+z*35.+n*48. && n>.34+.5*z) c=mix(sun,vec3(.98,.51,.4),n);
    if (n>.944 && fract(cell.y)<.57) c=mix(c,foam,.31+.29*wave);
    float line=abs(abs(lane)-401.);
    if (line<11. && fract(depth/77.)<.56) c=mix(c,foam,.67);
    if (line<3.) c=foam;
    if (abs(lane)>418.) c*=vec3(.83,.79,.92);
    return c;
}
vec3 obstacle(vec3 c,vec2 p,vec4 v,float t) {
    if (v.w==0. || max(abs(p.x-v.x),abs(p.y-v.y))>44.*v.z) return c;
    vec2 q=(p-v.xy)/v.z;
    float shadow=length((q-vec2(0,14))*vec2(.8,2.9));
    if (shadow<19.) c=mix(c,navy,.58);
    if (abs(shadow-22.-sin(t*3.))<1.6) c=mix(c,foam,.8);
    q.y+=3.*sin(t*3.+v.x*.01);
    float d=length(q);
    if (v.w>0.) {
        c+=vec3(.44,.19,.03)*exp(-d*d/505.);
        float u=abs(q.x)/(.80+.18*cos(t*4.));
        float a=u+abs(q.y)*.86;
        if (a<20.) c=navy;
        if (a<17.) c=q.y<0.?sun:vec3(.96,.41,.035);
        if (a<13.) c=q.x<0.?gold:vec3(1.,.58,.05);
        if (a<8.) c=vec3(1.,1.,.79);
        vec2 glint=abs(q-vec2(11,-12));
        if (min(glint.x,glint.y)<1.2 && length(glint)<5.+3.*sin(t*5.)) c=vec3(1);
    } else {
        vec2 a=abs(q);
        vec2 b=vec2(abs(a.x-a.y),a.x+a.y)*.7071;
        if ((min(a.x,a.y)<3.6 && d<24.) || (b.x<3.6 && d<23.)) c=navy;
        if ((min(a.x,a.y)<2. || b.x<2.) && d<22.) c=pink;
        if (d<17.) c=navy;
        if (d<14.) c=mix(vec3(.52,.015,.21),pink,1.-smoothstep(-9.,9.,q.y));
        if (d<11.) c=vec3(.19,.035,.16);
        if (b.x<1.9 && d<8.) c=vec3(1.,.84,.77);
    }
    return c;
}
vec3 racer(vec3 c,vec2 p,float t) {
    vec2 q=p-vec2(s.pose.x,342.);
    float turn=s.pose.y*.00062;
    if (q.y>8.) {
        float dy=q.y-8.;
        float wake=abs(q.x+turn*dy*1.45);
        float edge=12.+dy*.58;
        float scatter=noise2d(floor(vec2(wake/3.,(dy-s.pose.w*245.)/5.)));
        if (wake<edge+4.) c=mix(c,vec3(.21,.88,.94),.25*(1.-dy/124.));
        if (abs(wake-edge)<(1.+scatter*5.) && scatter>.17) c=mix(c,foam,1.-dy*.004);
        if (abs(wake-7.-dy*.12)<(scatter*10.+2.) && dy<20.+scatter*59.)
            c=mix(foam,vec3(.04,.77,.93),dy/84.);
    }
    q.y-=1.6*sin(t*4.);
    q=mat2(1.,-turn,turn,1.)*q;
    float x=abs(q.x),y=q.y,w=min(16.,(y+32.)*.48);
    if (length((q-vec2(3,6))*vec2(1.7,1))<27.) c=mix(c,navy,.5);
    if (x<w+3. && y<23.) c=navy;
    if (x<w && y<20.) c=q.x>0.?vec3(.76,.87,.94):vec3(1.);
    if (x<w-2. && y<16. && x>9.) c=vec3(1.,.30,.16);
    if (x<2. && y> -23. && y< -8.) c=vec3(1.,.30,.16);
    if (x<8. && y> -10.+x*.6 && y<12.) c=navy;
    if (x<6. && y> -7.+x*.6 && y<7.) c=vec3(.02,.53,.74);
    if (x<6. && y> -7.+x*.6 && y< -4.+x*.6) c=foam;
    if (abs(x-10.)<4. && abs(y-20.)<5.) c=navy;
    if (abs(x-10.)<2.5 && abs(y-23.)<2.) c=foam;
    if (s.mode.y==2.) {
        float radius=s.mode.z*105.;
        if (abs(length(q)-radius)<4. && radius<70.) c=sun;
        if (length(q)<17.+noise2d(p)*13.) c=mix(pink,gold,noise2d(p));
    }
    return c;
}
void main() {
    vec2 p=floor(gl_FragCoord.xy);
    if (s.mode.w>0.) {
        ivec2 xy=ivec2((p-s.pose.xy)/s.mode.w);
        int i=xy.x/6;
        if (i>=24 || xy.x%6==5 || xy.y>=6) discard;
        uint glyph=s.data[i/4][i%4];
        if (((glyph>>(xy.y*5+4-xy.x%6))&1u)==0u) discard;
        pixel=vec4(s.mode.rgb*(1.-.035*float(xy.y)),1);
        return;
    }
    float t=s.pose.z;
    vec3 c=p.y<horizon?sky(p,t):ocean(p,s.pose.w,t);
    for (int i=0;i<6;i++) c=obstacle(c,p,uintBitsToFloat(s.data[i]),t);
    c=racer(c,p,t);
    if (p.y<45.) c*=.56+.44*p.y/45.;
    if (p.y>=409.) c=mix(c,navy,.92);
    if (p.y==409.) c=vec3(.13,.58,.68);
    if (s.mode.y!=1. && p.y>165. && p.y<201. && abs(p.x-384.)<222.)
        c=mix(c,navy,.86);
    pixel=vec4(c+s.mode.x*vec3(.31,.21,.03),1);
}
*/
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <vulkan/vulkan.h>
#include <SDL3/SDL.h>
#include <SDL3/SDL_vulkan.h>
#include "sea_vert.h"
#include "sea_frag.h"

enum { W = 768, H = 448 };
enum { READY, RUN, OVER };
typedef struct { float x, y, z, type; } Item;
typedef struct {
    float pose[4], mode[4];
    union { Item item[6]; uint32_t glyph[24]; };
} Scene;
_Static_assert(sizeof(Scene) == 128, "Vulkan push constant layout");
typedef struct {
    float x, vx, dist, flash, age, next[2];
    int state, score, best, bonus, pending, from;
    unsigned course;
    Item items[6];
} Race;

static void reset(Race *r, int state)
{
    *r = (Race){.x=384, .state=state, .best=r->best, .next={1.35f, 3.15f}};
}

// Three objects in each row. Project into screen pixels before testing
// collision, so the shape the player sees has the correct apparent speed.
static void project(Race *r)
{
    static const int course[][3] = {
        {117, 651, 436}, {384, 614, 192}, {120, 295, 542}, {420, 714, 279},
        {242, 503, 370}, {106, 372, 588}, {294, 649, 472}, {54, 521, 227},
    };
    for (int row = 0; row < 2; ++row) {
        float z = 1.f / (1.f + .52f * (r->next[row] - r->dist));
        const int *lane = course[(r->course + (r->next[row] > r->next[1-row])) % 8];
        for (int col = 0; col < 3; ++col) {
            Item *item = &r->items[row*3 + col];
            item->x = 384 + (lane[col] - 384) * z;
            item->y = 154 + 188*z;
            item->z = z;
            if (col < 2) item->type = -1;
        }
    }
}

static void start(Race *r, int state)
{
    reset(r, state);
    r->items[2].type = r->items[5].type = 1;
    project(r);
}

static void steer(Race *r, int dir)
{
    if (r->state == OVER) return;
    r->state = RUN;
    r->pending = dir;
    r->from = (int)lroundf(r->x);
    r->vx = 233.f * dir;
}

static void step(Race *r, int dir)
{
    const float dt = 1.f/120;
    r->age += dt;
    if (r->state != RUN) return;
    r->flash = fmaxf(0, r->flash - dt*6);
    r->vx += ((float)dir*390 - r->vx) * (dir ? 9 : 5) * dt;
    r->x += r->vx*dt;
    if (r->x < 44 || r->x > W-44) {
        r->x = fmaxf(44, fminf(W-44, r->x));
        r->vx *= -.38f;
    }
    r->dist += dt * fminf(1.9f, 1 + .014f*r->dist);
    for (int row = 0; row < 2; ++row) {
        if (r->dist > r->next[row]+.9f) {
            r->next[row] += 3.6f;
            ++r->course;
            r->items[row*3+2].type = 1;
        }
    }
    project(r);
    for (int i = 0; i < 6; ++i) {
        Item *v = &r->items[i];
        if (v->type == 0) continue;
        float dx = (r->x-v->x)/(13+v->z*16);
        float dy = (342-v->y)/(22+v->z*16);
        if (dx*dx + dy*dy >= 1) continue;
        if (v->type < 0) {
            r->state = OVER;
            r->age = 0;
            r->pending = 0;
            break;
        }
        v->type = 0;
        r->bonus += 100;
        r->flash = 1;
    }
    r->score = (int)(r->dist*20) + r->bonus;
    if (r->score > r->best) r->best = r->score;
}

static void fail(const char *msg)
{
    fprintf(stderr, "A2000: ARCADE FAIL %s\n", msg);
    exit(EXIT_FAILURE);
}
#define CHECK(call) do { VkResult result = (call); if (result != VK_SUCCESS) { \
    fprintf(stderr, "A2000: ARCADE FAIL %s returned %d\n", #call, result); \
    exit(EXIT_FAILURE); } } while (0)

static VkDevice dev;
static VkPipelineLayout layout;
static const VkFormat format = VK_FORMAT_B8G8R8A8_UNORM;
static const VkImageSubresourceRange color = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
static VkShaderModule shader(const uint32_t *code, size_t size)
{
    VkShaderModule module;
    VkShaderModuleCreateInfo info = {.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = size, .pCode = code};
    CHECK(vkCreateShaderModule(dev, &info, NULL, &module));
    return module;
}

static VkPipeline pipeline(VkPipelineLayout layout, VkShaderModule vs, VkShaderModule fs)
{
    VkPipelineShaderStageCreateInfo stages[] = {
        {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = vs, .pName = "main"},
        {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = fs, .pName = "main"}};
    VkPipelineVertexInputStateCreateInfo inputs = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    VkPipelineInputAssemblyStateCreateInfo assembly = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
        .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST};
    VkViewport viewport = {0, 0, W, H, 0, 1};
    VkRect2D rect = {{0, 0}, {W, H}};
    VkPipelineViewportStateCreateInfo view = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
        .viewportCount = 1, .pViewports = &viewport, .scissorCount = 1, .pScissors = &rect};
    VkPipelineRasterizationStateCreateInfo raster = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
        .polygonMode = VK_POLYGON_MODE_FILL, .lineWidth = 1};
    VkPipelineMultisampleStateCreateInfo samples = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
        .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT};
    VkPipelineColorBlendAttachmentState rgba = {.colorWriteMask = 15};
    VkPipelineColorBlendStateCreateInfo blend = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
        .attachmentCount = 1, .pAttachments = &rgba};
    VkPipelineRenderingCreateInfo rendering = {.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
        .colorAttachmentCount = 1, .pColorAttachmentFormats = &format};
    VkDynamicState scissor = VK_DYNAMIC_STATE_SCISSOR;
    VkPipelineDynamicStateCreateInfo dynamic = {.sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
        .dynamicStateCount = 1, .pDynamicStates = &scissor};
    VkGraphicsPipelineCreateInfo info = {.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
        .pDynamicState = &dynamic, .pNext = &rendering, .stageCount = 2, .pStages = stages, .pVertexInputState = &inputs,
        .pInputAssemblyState = &assembly, .pViewportState = &view, .pRasterizationState = &raster,
        .pMultisampleState = &samples, .pColorBlendState = &blend, .layout = layout};
    VkPipeline result_pipeline;
    CHECK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &info, NULL, &result_pipeline));
    return result_pipeline;
}

static void transition(VkCommandBuffer cmd, VkImage image, VkImageLayout old, VkImageLayout next,
                       VkPipelineStageFlags src, VkAccessFlags before,
                       VkPipelineStageFlags dst, VkAccessFlags after)
{
    VkImageMemoryBarrier barrier = {.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .srcAccessMask = before, .dstAccessMask = after, .oldLayout = old, .newLayout = next,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .image = image, .subresourceRange = color};
    vkCmdPipelineBarrier(cmd, src, dst, 0, 0, NULL, 0, NULL, 1, &barrier);
}

// Hand-drawn 5x6 lettering, one 30-bit glyph per GPU word.
#define G(a,b,c,d,e,f) ((a)|(b)<<5|(c)<<10|(d)<<15|(e)<<20|(f)<<25)
static const uint32_t glyphs[128] = {
    ['0']=G(14,17,21,21,17,14), ['1']=G(4,12,4,4,4,14), ['2']=G(30,1,2,12,16,31),
    ['3']=G(30,1,14,1,1,30), ['4']=G(2,6,10,18,31,2), ['5']=G(31,16,30,1,1,30),
    ['6']=G(14,16,30,17,17,14), ['7']=G(31,1,2,4,8,8), ['8']=G(14,17,14,17,17,14),
    ['9']=G(14,17,17,15,1,14), ['A']=G(14,17,17,31,17,17), ['B']=G(30,17,30,17,17,30),
    ['C']=G(15,16,16,16,16,15), ['D']=G(30,17,17,17,17,30), ['E']=G(31,16,30,16,16,31),
    ['F']=G(31,16,30,16,16,16), ['G']=G(15,16,16,23,17,15), ['H']=G(17,17,31,17,17,17),
    ['I']=G(31,4,4,4,4,31), ['L']=G(16,16,16,16,16,31), ['M']=G(17,27,21,17,17,17),
    ['N']=G(17,25,21,19,17,17), ['O']=G(14,17,17,17,17,14), ['P']=G(30,17,17,30,16,16),
    ['R']=G(30,17,17,30,18,17), ['S']=G(15,16,14,1,1,30), ['T']=G(31,4,4,4,4,4),
    ['U']=G(17,17,17,17,17,14), ['V']=G(17,17,17,17,10,4), ['W']=G(17,17,17,21,27,17),
    ['X']=G(17,10,4,4,10,17), ['/']=G(1,2,4,4,8,16), ['+']=G(0,4,31,4,0,0),
    ['<']=G(2,4,8,8,4,2), ['>']=G(8,4,2,2,4,8)
};

static void draw(VkCommandBuffer cmd, const Scene *s, int x, int y, int w, int h)
{
    VkRect2D rect = {{x,y},{w,h}};
    vkCmdSetScissor(cmd, 0, 1, &rect);
    vkCmdPushConstants(cmd, layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(*s), s);
    vkCmdDraw(cmd, 3, 1, 0, 0);
}

static void text(VkCommandBuffer cmd, const char *msg, int cx, int y, int size, unsigned rgb)
{
    int len = (int)strlen(msg), width = (6*len-1)*size, x = cx-width/2;
    if (len < 1 || len > 24 || x < 0 || x+width > W || y < 0 || y+6*size > H)
        fail("bad text bounds");
    Scene line = {.pose={x,y}, .mode={(rgb>>16)/255.f, ((rgb>>8)&255)/255.f, (rgb&255)/255.f, size}};
    for (int i = 0; i < len; ++i) line.glyph[i] = glyphs[(unsigned char)msg[i]];
    draw(cmd, &line, x, y, width, 6*size);
}

static void paint(VkCommandBuffer cmd, const Race *r, float time)
{
    Scene sea = {.pose={r->x,r->vx,time,r->dist}, .mode={r->flash,r->state,r->age}};
    memcpy(sea.item, r->items, sizeof(r->items));
    draw(cmd, &sea, 0, 0, W, H);
    const unsigned white = 0xfffee9, mint = 0x7affec, yellow = 0xffda62;
    char score[16];
    text(cmd, "SCORE", 48, 18, 2, mint);
    snprintf(score, sizeof(score), "%06d", r->score % 1000000);
    text(cmd, score, 139, 15, 3, yellow);
    text(cmd, "BEST", 606, 18, 2, mint);
    snprintf(score, sizeof(score), "%06d", r->best % 1000000);
    text(cmd, score, 694, 15, 3, white);
    if (r->state != RUN) {
        const char *title = r->state == READY ? "TIDE RUNNER" : "RUN OVER";
        text(cmd, title, 387, 94, 8, 0x30123c);
        text(cmd, title, 385, 90, 8, 0xf03d54);
        text(cmd, title, 384, 86, 8, 0xfff9cd);
        if (r->state == READY) text(cmd, "GOLD +100 / DODGE MINES", 384, 175, 3, white);
        else text(cmd, "SPACE TO RESTART", 384, 175, 3, yellow);
    } else if (r->flash > 0) text(cmd, "+100", 384, 65, 4, yellow);
    text(cmd, "<  >  STEER", 119, 423, 2, mint);
    text(cmd, r->state == RUN ? "R  RESET" : "SPACE  START", 384, 423, 2, white);
    text(cmd, "ESC  EXIT", 655, 423, 2, mint);
}

static void record(VkCommandBuffer cmd, VkPipeline graphics, VkImage image, VkImageView view,
                   const Race *r, float time)
{
    VkCommandBufferBeginInfo begin = {.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags=VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
    CHECK(vkBeginCommandBuffer(cmd, &begin));
    transition(cmd, image, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
               VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, 0, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
               VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT);
    VkRenderingAttachmentInfo target = {.sType=VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
        .imageView=view, .imageLayout=VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        .loadOp=VK_ATTACHMENT_LOAD_OP_DONT_CARE, .storeOp=VK_ATTACHMENT_STORE_OP_STORE};
    VkRenderingInfo rendering = {.sType=VK_STRUCTURE_TYPE_RENDERING_INFO,
        .renderArea.extent={W,H}, .layerCount=1, .colorAttachmentCount=1, .pColorAttachments=&target};
    vkCmdBeginRendering(cmd, &rendering);
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, graphics);
    paint(cmd, r, time);
    vkCmdEndRendering(cmd);
}

static VkPipeline init_pipeline(void)
{
    VkPushConstantRange range = {.stageFlags=VK_SHADER_STAGE_FRAGMENT_BIT, .size=sizeof(Scene)};
    VkPipelineLayoutCreateInfo info = {.sType=VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
        .pushConstantRangeCount=1, .pPushConstantRanges=&range};
    CHECK(vkCreatePipelineLayout(dev, &info, NULL, &layout));
    VkShaderModule vs = shader(sea_vert, sizeof(sea_vert)), fs = shader(sea_frag, sizeof(sea_frag));
    VkPipeline graphics = pipeline(layout, vs, fs);
    vkDestroyShaderModule(dev, fs, NULL);
    vkDestroyShaderModule(dev, vs, NULL);
    return graphics;
}

static VkPhysicalDevice gpu;
static VkQueue queue;
static VkSwapchainKHR swapchain;
static VkImage images[16];
static VkImageView views[16];
static uint32_t count;
static VkPipeline graphics;
static VkCommandPool pool;
static VkCommandBuffer cmd;
static VkFence fence;

static void device(VkInstance instance, VkSurfaceKHR surface, dev_t node)
{
    uint32_t n = 1;
    CHECK(vkEnumeratePhysicalDevices(instance, &n, &gpu));
    if (n != 1) fail("expected one physical device");
    VkPhysicalDeviceDrmPropertiesEXT drm = {.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT};
    VkPhysicalDeviceDriverProperties driver = {.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES,
        .pNext=&drm};
    VkPhysicalDeviceProperties2 prop = {.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
        .pNext=&driver};
    vkGetPhysicalDeviceProperties2(gpu, &prop);
    const VkPhysicalDeviceProperties *p = &prop.properties;
    if (p->vendorID != 0x10de || p->deviceID != 0x2531 || !strstr(p->deviceName, "GA106") ||
        driver.driverID != VK_DRIVER_ID_MESA_NVK || strcmp(driver.driverName, "NVK") ||
        !drm.hasRender || drm.renderMajor != major(node) || drm.renderMinor != minor(node))
        fail("expected NVK GA106 on the selected render node");

    VkQueueFamilyProperties families[16];
    vkGetPhysicalDeviceQueueFamilyProperties(gpu, &n, NULL);
    if (!n || n > 16) fail("queue family count");
    vkGetPhysicalDeviceQueueFamilyProperties(gpu, &n, families);
    VkBool32 supported;
    CHECK(vkGetPhysicalDeviceSurfaceSupportKHR(gpu, 0, surface, &supported));
    if (!(families[0].queueFlags & VK_QUEUE_GRAPHICS_BIT) || !supported)
        fail("graphics family cannot present to Wayland");

    const float priority = 1;
    VkDeviceQueueCreateInfo q = {.sType=VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
        .queueCount=1, .pQueuePriorities=&priority};
    VkPhysicalDeviceDynamicRenderingFeatures dynamic = {
        .sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_FEATURES, .dynamicRendering=VK_TRUE};
    const char *ext[] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
    VkDeviceCreateInfo info = {.sType=VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        .pNext=&dynamic, .queueCreateInfoCount=1, .pQueueCreateInfos=&q,
        .enabledExtensionCount=1, .ppEnabledExtensionNames=ext};
    CHECK(vkCreateDevice(gpu, &info, NULL, &dev));
    vkGetDeviceQueue(dev, 0, 0, &queue);
}

static void setup(VkSurfaceKHR surface)
{
    VkSurfaceCapabilitiesKHR caps;
    CHECK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(gpu, surface, &caps));
    if (!(caps.supportedUsageFlags & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT) ||
        !(caps.supportedCompositeAlpha & 3) ||
        (caps.currentExtent.width != UINT32_MAX &&
         (caps.currentExtent.width != W || caps.currentExtent.height != H)) ||
        caps.minImageExtent.width > W || caps.minImageExtent.height > H ||
        caps.maxImageExtent.width < W || caps.maxImageExtent.height < H)
        fail("expected fixed 768x448 color surface");
    VkSurfaceFormatKHR formats[64];
    uint32_t n = 64;
    CHECK(vkGetPhysicalDeviceSurfaceFormatsKHR(gpu, surface, &n, formats));
    bool ok = false;
    for (uint32_t i=0; i<n; ++i)
        if (formats[i].format == format && formats[i].colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR)
            ok = true;
    if (!ok) fail("BGRA8 UNORM unavailable");
    VkSwapchainCreateInfoKHR chain = {.sType=VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,
        .surface=surface, .minImageCount=caps.minImageCount, .imageFormat=format,
        .imageColorSpace=VK_COLOR_SPACE_SRGB_NONLINEAR_KHR, .imageExtent={W,H}, .imageArrayLayers=1,
        .imageUsage=VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT, .preTransform=caps.currentTransform,
        .compositeAlpha=(caps.supportedCompositeAlpha & VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR) ?
            VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR : VK_COMPOSITE_ALPHA_PRE_MULTIPLIED_BIT_KHR,
        .presentMode=VK_PRESENT_MODE_FIFO_KHR, .clipped=VK_TRUE};
    CHECK(vkCreateSwapchainKHR(dev, &chain, NULL, &swapchain));
    count = 16;
    CHECK(vkGetSwapchainImagesKHR(dev, swapchain, &count, images));
    for (uint32_t i=0; i<count; ++i) {
        VkImageViewCreateInfo view = {.sType=VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
            .image=images[i], .viewType=VK_IMAGE_VIEW_TYPE_2D, .format=format, .subresourceRange=color};
        CHECK(vkCreateImageView(dev, &view, NULL, &views[i]));
    }
    graphics = init_pipeline();
    VkCommandPoolCreateInfo commands = {.sType=VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    CHECK(vkCreateCommandPool(dev, &commands, NULL, &pool));
    VkCommandBufferAllocateInfo cb = {.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        .commandPool=pool, .commandBufferCount=1};
    CHECK(vkAllocateCommandBuffers(dev, &cb, &cmd));
    VkFenceCreateInfo fi = {.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    CHECK(vkCreateFence(dev, &fi, NULL, &fence));
    printf("A2000: ARCADE DEVICE driver=NVK gpu=GA106 format=BGRA8_UNORM size=%dx%d images=%u\n", W,H,count);
}

static void wait_fence(void)
{
    CHECK(vkWaitForFences(dev, 1, &fence, VK_TRUE, 3000000000ull));
    CHECK(vkResetFences(dev, 1, &fence));
}

static void frame(const Race *r, float time)
{
    uint32_t i;
    VkResult acquire = vkAcquireNextImageKHR(dev, swapchain, 3000000000ull, VK_NULL_HANDLE, fence, &i);
    if (acquire != VK_SUBOPTIMAL_KHR) CHECK(acquire);
    wait_fence();
    CHECK(vkResetCommandPool(dev, pool, 0));
    record(cmd, graphics, images[i], views[i], r, time);
    transition(cmd, images[i], VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
               VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
               VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0);
    CHECK(vkEndCommandBuffer(cmd));
    VkSubmitInfo submit = {.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount=1, .pCommandBuffers=&cmd};
    CHECK(vkQueueSubmit(queue, 1, &submit, fence));
    wait_fence();
    VkPresentInfoKHR present = {.sType=VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,
        .swapchainCount=1, .pSwapchains=&swapchain, .pImageIndices=&i};
    VkResult result_present = vkQueuePresentKHR(queue, &present);
    if (result_present != VK_SUBOPTIMAL_KHR) CHECK(result_present);
}

static const char *arrow(int dir) { return dir > 0 ? "right" : "left"; }

static bool input(Race *r)
{
    SDL_Event e;
    while (SDL_PollEvent(&e)) {
        if (e.type == SDL_EVENT_QUIT || e.type == SDL_EVENT_WINDOW_CLOSE_REQUESTED) return false;
        if (e.type != SDL_EVENT_KEY_DOWN || e.key.repeat) continue;
        int dir = 0;
        switch (e.key.scancode) {
        case SDL_SCANCODE_ESCAPE:
            puts("A2000: ARCADE KEY key=esc");
            return false;
        case SDL_SCANCODE_LEFT: case SDL_SCANCODE_A: dir = -1; break;
        case SDL_SCANCODE_RIGHT: case SDL_SCANCODE_D: dir = 1; break;
        case SDL_SCANCODE_R:
            puts("A2000: ARCADE KEY key=r");
            start(r, READY);
            continue;
        case SDL_SCANCODE_SPACE:
            puts("A2000: ARCADE KEY key=space");
            if (r->state != RUN) start(r, RUN);
            continue;
        default: continue;
        }
        printf("A2000: ARCADE KEY key=%s\n", arrow(dir));
        steer(r, dir);
    }
    return true;
}

int main(int argc, char **argv)
{
    setbuf(stdout, NULL);
    struct stat status;
    if (argc != 2 || stat(argv[1], &status) || !S_ISCHR(status.st_mode)) return 2;
    if (!SDL_Init(SDL_INIT_VIDEO)) fail(SDL_GetError());
    if (strcmp(SDL_GetCurrentVideoDriver(), "wayland")) fail("expected Wayland");
    SDL_Window *window = SDL_CreateWindow("Nova / Tide Runner", W, H,
        SDL_WINDOW_VULKAN | SDL_WINDOW_BORDERLESS);
    if (!window) fail(SDL_GetError());
    uint32_t n;
    const char *const *extensions = SDL_Vulkan_GetInstanceExtensions(&n);
    if (!extensions) fail(SDL_GetError());
    VkApplicationInfo app = {.sType=VK_STRUCTURE_TYPE_APPLICATION_INFO,
        .pApplicationName="Tide Runner", .apiVersion=VK_API_VERSION_1_3};
    VkInstanceCreateInfo ci = {.sType=VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
        .pApplicationInfo=&app, .enabledExtensionCount=n, .ppEnabledExtensionNames=extensions};
    VkInstance instance;
    CHECK(vkCreateInstance(&ci, NULL, &instance));
    VkSurfaceKHR surface;
    if (!SDL_Vulkan_CreateSurface(window, instance, NULL, &surface)) fail(SDL_GetError());
    device(instance, surface, status.st_rdev);
    setup(surface);

    Race race = {0};
    start(&race, READY);
    int last = -1, bonus = 0;
    unsigned frames = 0;
    Uint64 begin = SDL_GetTicksNS(), previous = begin;
    double debt = 0;
    while (input(&race)) {
        Uint64 now = SDL_GetTicksNS();
        debt += fmin(.10, (now-previous)*1e-9);
        previous = now;
        const bool *keys = SDL_GetKeyboardState(NULL);
        int dir = (keys[SDL_SCANCODE_RIGHT] || keys[SDL_SCANCODE_D]) -
                  (keys[SDL_SCANCODE_LEFT] || keys[SDL_SCANCODE_A]);
        while (debt >= 1./120) {
            step(&race, dir);
            debt -= 1./120;
        }
        frame(&race, (now-begin)*1e-9f);
        ++frames;
        if (last != race.state) {
            if (race.state == READY) puts("A2000: ARCADE READY x=384 y=342");
            if (race.state == RUN) printf("A2000: ARCADE RUN frame=%u\n", frames);
            if (race.state == OVER) printf("A2000: ARCADE OVER score=%d\n", race.score);
            last = race.state;
        }
        int x = (int)lroundf(race.x);
        if (race.pending && (x-race.from)*race.pending >= 16) {
            printf("A2000: ARCADE MOVE key=%s from=%d x=%d frame=%u\n",
                   arrow(race.pending), race.from, x, frames);
            race.pending = 0;
        }
        if (race.bonus > bonus) printf("A2000: ARCADE GOLD score=%d\n", race.score);
        bonus = race.bonus;
    }
    CHECK(vkDeviceWaitIdle(dev));
    vkDestroyFence(dev, fence, NULL);
    vkDestroyCommandPool(dev, pool, NULL);
    vkDestroyPipeline(dev, graphics, NULL);
    vkDestroyPipelineLayout(dev, layout, NULL);
    for (uint32_t i=0; i<count; ++i) vkDestroyImageView(dev, views[i], NULL);
    vkDestroySwapchainKHR(dev, swapchain, NULL);
    vkDestroyDevice(dev, NULL);
    SDL_Vulkan_DestroySurface(instance, surface, NULL);
    vkDestroyInstance(instance, NULL);
    SDL_DestroyWindow(window);
    SDL_Quit();
    printf("A2000: ARCADE EXIT frames=%u score=%d\n", frames, race.score);
    return 0;
}
