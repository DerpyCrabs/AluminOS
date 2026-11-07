/* SPDX-License-Identifier: MIT */
#include "nvk_native_scene.h"
#include "nvk_native_wsi_present.h"
#include "skia_native_context.h"
#include <stdlib.h>

/* Exercise an application-owned device with real rendering and scanout reads.
 * The caller continues using the original scene afterwards, proving that the
 * borrowed scene teardown did not destroy its Vulkan device or instance. */
bool aluminos_nvk_scene_qualify_borrowed(struct aluminos_nvk_scene *owner)
{
   struct aluminos_skia_context context;
   if (aluminos_nvk_scene_skia_context(owner,&context)!=VK_SUCCESS) return false;
   size_t stride=(size_t)context.width*4,bytes=stride*context.height;
   unsigned char *pixels=malloc(bytes);
   if (!pixels) return false;
   bool ok=true;
   for (unsigned cycle=0;cycle<2 && ok;cycle++) {
      struct aluminos_nvk_scene *scene=NULL;
      if (aluminos_nvk_scene_create_on_device(context.device,context.queue,&scene)!=VK_SUCCESS) {ok=false;break;}
      struct aluminos_nvk_scene_draw draw={.width=context.width,.height=context.height,
         .color={cycle ? 1.0f : 0.0f,0.0f,cycle ? 0.0f : 1.0f,1.0f}};
      uint64_t stamp=0;
      ok=aluminos_nvk_scene_begin(scene)==VK_SUCCESS &&
         aluminos_nvk_scene_present(scene,&draw,1,&stamp)==VK_SUCCESS && stamp &&
         aluminos_nvk_scene_readback(scene,pixels,bytes,stride)==VK_SUCCESS;
      for (size_t i=0;i<bytes && ok;i+=4)
         ok=pixels[i]==(cycle?0:255) && pixels[i+1]==0 && pixels[i+2]==(cycle?255:0) && pixels[i+3]==255;
      aluminos_nvk_scene_destroy(scene);
   }
   free(pixels);
   return ok && aluminos_nvk_wsi_presenter_qualify(context.device,context.queue);
}
