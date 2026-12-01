#include <stdint.h>
#include <stdlib.h>

int32_t aluminos_nvk_scene_destroy(void *scene)
{
    if (!scene)
        abort();
    return getenv("ALUMINOS_SCENE_DESTROY_FAILURE") ? -4 : 0;
}
