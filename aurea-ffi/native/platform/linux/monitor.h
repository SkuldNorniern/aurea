#ifndef NATIVE_GUI_LINUX_MONITOR_H
#define NATIVE_GUI_LINUX_MONITOR_H

#include "common/platform_api.h"

/* Tells windows (lifecycle code 17) when monitors come or go; safe to call again. */
void ng_linux_watch_monitors(void);
int ng_linux_monitor_count(void);
int ng_linux_monitor_get(int index, int* rects, float* scale, int* millihertz, char* name, int name_cap);
/* The index of the monitor most of `window` is on, or a negative error. */
int ng_linux_window_monitor(NGHandle window);

#endif
