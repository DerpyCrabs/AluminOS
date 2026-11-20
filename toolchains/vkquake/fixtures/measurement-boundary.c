#include <assert.h>
#include <stdbool.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
static struct { bool timedemo; int td_startframe; double td_starttime; } cls = {true, 10, 100};
static struct { int width, height; } vid = {1920, 1280};
static struct { unsigned sample_count; } vulkan_globals = {1};
static int host_framecount = 14;
static double realtime = 100.006;
static double td_intervals[] = {.001, .002, .003};
static unsigned td_intervals_count = 3;
static int td_overflow = 0;
static bool td_capture = true, capture_active = true;
static int rows, ends, headers;
static bool phases_printed, report_visible;
static int flush_report(FILE *stream) {
    assert(stream == stdout);
    report_visible = phases_printed && (!td_capture || ends == 1);
    return 0;
}
#define fflush flush_report
static double Cvar_VariableValue(const char *name) { return !strcmp(name,"vid_fsaa") ? 4 : 0; }
static void GL_TimeDemoGPUEnd(void) { capture_active = false; realtime += 10; }
static void Host_PrintCPUPhases(void) { assert(!capture_active); phases_printed = true; realtime += 10; }
static void Con_Printf(const char *format, ...) {
    assert(!capture_active);
    char line[512]; va_list ap; va_start(ap,format); vsnprintf(line,sizeof line,format,ap); va_end(ap);
    if (!strncmp(line,"timedemo-timing frames=",strlen("timedemo-timing frames="))) {
        int frames,samples,overflow,width,height,vsync,msaa; double seconds;
        assert(sscanf(line,"timedemo-timing frames=%d samples=%d overflow=%d width=%d height=%d vsync=%d msaa=%d seconds=%lf",
            &frames,&samples,&overflow,&width,&height,&vsync,&msaa,&seconds)==8);
        assert(frames==3 && samples==3 && !overflow && width==1920 && height==1280 && vsync==0 && msaa==1);
        assert(seconds>.005999999 && seconds<.006000001); headers++;
    } else if (!strncmp(line,"timedemo-frame ",15)) rows++;
    else if (!strcmp(line,"timedemo-timing-end\n")) ends++;
    realtime += 10;
}
static bool quit_requested;
static int quits;
static int COM_CheckParm(const char *name) {
    assert(!strcmp(name, "-timedemo-quit"));
    return quit_requested;
}
static void Cbuf_AddText(const char *command) {
    assert(report_visible && !strcmp(command, "quit\n"));
    ++quits;
}
/* PRODUCTION_FINISH */
int main(void) {
    CL_FinishTimeDemo();
    assert(!cls.timedemo && headers==1 && rows==3 && ends==1 && report_visible && quits==0);
    quit_requested = true;
    td_capture = report_visible = phases_printed = false;
    capture_active = cls.timedemo = true;
    CL_FinishTimeDemo();
    assert(!cls.timedemo && report_visible && quits==1);
    return 0;
}
