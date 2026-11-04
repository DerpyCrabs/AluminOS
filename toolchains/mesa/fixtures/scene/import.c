/* SPDX-License-Identifier: MIT */
/* Production import/release/upload bodies are inserted at PRODUCTION below. */
#include "nvk_native_scene_image.h"
#include <assert.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
static unsigned polls, releases, views, destroyed, binds, unbinds, uploads;
static VkResult ready, view_result, bind_result, unbind_result;
static VkResult poll_ready(void *owner) { assert(owner==(void*)42); polls++; return ready; }
static void release_owner(void *owner) { assert(owner==(void*)42); releases++; }
static VkResult create_view(VkDevice d,const VkImageViewCreateInfo *i,const VkAllocationCallbacks *a,VkImageView *v) {
    (void)d;(void)a;views++;assert(i->image==(VkImage)1);
    assert(i->format==VK_FORMAT_R8G8B8A8_UNORM);assert(i->subresourceRange.levelCount==1);
    if(view_result==VK_SUCCESS)*v=(VkImageView)2;
    return view_result;
}
static void destroy_view(VkDevice d,VkImageView v,const VkAllocationCallbacks *a) {
    (void)d;(void)a;assert(v==(VkImageView)2);destroyed++;
}
static struct { PFN_vkCreateImageView CreateImageView; PFN_vkDestroyImageView DestroyImageView; }
    dispatch={create_view,destroy_view};
#define VK(s) (&dispatch)
/* TYPES */
struct aluminos_nvk_scene {
    VkDevice device; VkCommandBuffer cmd; int compositor;
    struct aluminos_nvk_surface *surfaces;
    bool recording,pending,failed;
};
static VkResult aluminos_nvk_compositor_bind(VkDevice d,int *c,struct aluminos_nvk_texture *t,VkDescriptorSet *s) {
    (void)d;(void)c;binds++;assert(t->image==(VkImage)1);assert(t->layout==VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
    *s=(VkDescriptorSet)3;return bind_result;
}
static VkResult aluminos_nvk_compositor_unbind(VkDevice d,int *c,VkDescriptorSet s) {
    (void)d;(void)c;assert(s==(VkDescriptorSet)3);unbinds++;return unbind_result;
}
static void aluminos_nvk_texture_destroy(VkDevice d,struct aluminos_nvk_texture *t) {
    (void)d;(void)t;assert(!"borrowed image must never enter texture destruction");
}
static VkResult aluminos_nvk_texture_upload(VkDevice d,VkCommandBuffer c,struct aluminos_nvk_texture *t,
    const void *p,size_t b,size_t stride,const struct aluminos_nvk_texture_rect *r,uint32_t n,uint64_t *copied) {
    (void)d;(void)c;(void)t;(void)p;(void)b;(void)stride;(void)r;(void)n;(void)copied;uploads++;return VK_SUCCESS;
}
/* PRODUCTION */
int main(void) {
    struct aluminos_nvk_scene s={0};
    struct aluminos_nvk_surface *p=(void*)99;
    struct aluminos_nvk_published_image image={(VkImage)1,VK_FORMAT_R8G8B8A8_UNORM,80,64,(void*)42,poll_ready,release_owner};
    ready=VK_NOT_READY;
    assert(aluminos_nvk_scene_import(&s,&image,&p)==VK_NOT_READY);
    assert(!p&&polls==1&&!views&&!binds&&!releases&&!s.surfaces);
    ready=VK_ERROR_DEVICE_LOST;
    assert(aluminos_nvk_scene_import(&s,&image,&p)==VK_ERROR_DEVICE_LOST);
    assert(!p&&polls==2&&!views&&!releases);
    ready=VK_SUCCESS;view_result=VK_ERROR_OUT_OF_DEVICE_MEMORY;
    assert(aluminos_nvk_scene_import(&s,&image,&p)==view_result);
    assert(!p&&views==1&&!destroyed&&!binds&&!releases);
    view_result=VK_SUCCESS;bind_result=VK_ERROR_OUT_OF_POOL_MEMORY;
    assert(aluminos_nvk_scene_import(&s,&image,&p)==bind_result);
    assert(!p&&views==2&&destroyed==1&&binds==1&&!releases&&!s.surfaces);
    bind_result=VK_SUCCESS;
    assert(aluminos_nvk_scene_import(&s,&image,&p)==VK_SUCCESS);
    assert(p&&s.surfaces==p&&!p->texture.memory&&!p->texture.staging&&!p->damage&&!releases);
    s.recording=true;
    uint64_t copied=99;
    assert(aluminos_nvk_scene_upload(&s,p,NULL,0,0,&copied)!=VK_SUCCESS);
    assert(copied==0&&uploads==0);
    assert(aluminos_nvk_scene_release(&s,p)!=VK_SUCCESS&&!releases);
    s.recording=false;s.pending=true;
    assert(aluminos_nvk_scene_release(&s,p)!=VK_SUCCESS&&!releases);
    struct aluminos_nvk_surface *other=(void*)99;
    unsigned before=polls;
    assert(aluminos_nvk_scene_import(&s,&image,&other)!=VK_SUCCESS&&!other&&polls==before);
    s.pending=false;
    assert(aluminos_nvk_scene_release(&s,p)==VK_SUCCESS);
    assert(releases==1&&destroyed==2&&unbinds==1&&!s.surfaces);
    /* No live publication: arbitrary stale/non-member identity cannot release again. */
    assert(aluminos_nvk_scene_release(&s,(void*)99)!=VK_SUCCESS&&releases==1);
    image.width=0;before=polls;
    assert(aluminos_nvk_scene_import(&s,&image,&p)==VK_ERROR_FORMAT_NOT_SUPPORTED&&polls==before);
    image.width=80;
    assert(aluminos_nvk_scene_import(&s,&image,&p)==VK_SUCCESS);
    unbind_result=VK_ERROR_DEVICE_LOST;
    assert(aluminos_nvk_scene_release(&s,p)==unbind_result&&s.failed&&releases==1&&s.surfaces==p);
    /* Device teardown retains ownership until it explicitly destroys surfaces. */
    destroy_surface(&s,p);s.surfaces=NULL;
    assert(releases==2&&destroyed==3);
}
