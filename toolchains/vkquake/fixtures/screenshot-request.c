/* Execute the production command with a previous frame still consuming state. */
#include <assert.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <strings.h>
#include <time.h>
#define MAX_OSPATH 1024
#define SCREENSHOT_PREFIX "vkQuake"
#define q_snprintf snprintf
#define q_strcasecmp strcasecmp
#define FS_ENT_NONE 0
#define VK_FORMAT_B8G8R8A8_UNORM 1
#define VK_FORMAT_B8G8R8A8_SRGB 2
#define VK_FORMAT_R8G8B8A8_UNORM 3
#define VK_FORMAT_R8G8B8A8_SRGB 4
struct {int swap_chain_format;} vulkan_globals={1};
struct {const char *mapname;} cl={"start"};
char screenshot_ext[4]="old",screenshot_imagename[MAX_OSPATH]="previous";
const char *com_gamedir="/game";
int screenshot_quality,joins;
bool take_screenshot=true;
void GL_SynchronizeEndRenderingTask(void) {
    assert(!strcmp(screenshot_ext,"old"));
    assert(!strcmp(screenshot_imagename,"previous"));
    take_screenshot=false; /* Last action of the previous task. */
    joins++;
}
int Cmd_Argc(void){return 1;}
const char *Cmd_Argv(int i){(void)i;return "png";}
void Con_Printf(const char *fmt,...){(void)fmt;assert(false);}
void SCR_ScreenShot_Usage(void){assert(false);}
void SCR_GetScreenshotMapTitle(char *s,size_t n){snprintf(s,n,"Introduction");}
const char *va(const char *fmt,...){(void)fmt;return "Introduction-";}
int Sys_FileType(const char *path){(void)path;assert(joins==1);return FS_ENT_NONE;}
/* COMMAND */
int main(void){SCR_ScreenShot_f();assert(joins==1);assert(take_screenshot);assert(!strcmp(screenshot_ext,"png"));return 0;}
