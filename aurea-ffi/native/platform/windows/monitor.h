#ifndef AUREA_WINDOWS_MONITOR_H
#define AUREA_WINDOWS_MONITOR_H

#include "common/platform_api.h"
#include <windows.h>

/* The monitor at `index` of ng_windows_monitor_get's order, or NULL. */
HMONITOR ng_windows_monitor_at(int index);
/* The index of `monitor` in that order, or -1. */
int ng_windows_monitor_index(HMONITOR monitor);
int ng_windows_monitor_count(void);
/* In millihertz, 0 when unknown. */
int ng_windows_monitor_refresh(HMONITOR monitor);
int ng_windows_monitor_get(int index, int* rects, float* scale, int* millihertz, char* name, int name_cap);

#endif
