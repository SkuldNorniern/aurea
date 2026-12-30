#include "monitor.h"
#include "utils.h"
#include "common/errors.h"
#include <shellscalingapi.h>
#include <string.h>

#define AUREA_MAX_MONITORS 32

typedef struct {
    HMONITOR list[AUREA_MAX_MONITORS];
    int count;
} MonitorList;

static BOOL CALLBACK collect(HMONITOR monitor, HDC dc, LPRECT rect, LPARAM data) {
    (void)dc;
    (void)rect;
    MonitorList* all = (MonitorList*)data;
    if (all->count < AUREA_MAX_MONITORS) all->list[all->count++] = monitor;
    return TRUE;
}

static void list_monitors(MonitorList* all) {
    all->count = 0;
    EnumDisplayMonitors(NULL, NULL, collect, (LPARAM)all);
}

HMONITOR ng_windows_monitor_at(int index) {
    MonitorList all;
    list_monitors(&all);
    return index >= 0 && index < all.count ? all.list[index] : NULL;
}

int ng_windows_monitor_index(HMONITOR monitor) {
    MonitorList all;
    list_monitors(&all);
    for (int i = 0; i < all.count; i++) {
        if (all.list[i] == monitor) return i;
    }
    return -1;
}

int ng_windows_monitor_count(void) {
    MonitorList all;
    list_monitors(&all);
    return all.count;
}

static int refresh_of(const WCHAR* device) {
    DEVMODEW mode = {0};
    mode.dmSize = sizeof mode;
    if (!EnumDisplaySettingsW(device, ENUM_CURRENT_SETTINGS, &mode)) return 0;
    /* 0 and 1 mean the hardware default */
    return mode.dmDisplayFrequency > 1 ? (int)mode.dmDisplayFrequency * 1000 : 0;
}

int ng_windows_monitor_refresh(HMONITOR monitor) {
    MONITORINFOEXW info;
    info.cbSize = sizeof info;
    return GetMonitorInfoW(monitor, (MONITORINFO*)&info) ? refresh_of(info.szDevice) : 0;
}

int ng_windows_monitor_get(int index, int* rects, float* scale, int* millihertz, char* name, int name_cap) {
    HMONITOR monitor = ng_windows_monitor_at(index);
    if (!monitor || !rects || !scale || !millihertz) return NG_ERROR_INVALID_PARAMETER;
    MONITORINFOEXW info;
    info.cbSize = sizeof info;
    if (!GetMonitorInfoW(monitor, (MONITORINFO*)&info)) return NG_ERROR_PLATFORM_SPECIFIC;
    rects[0] = info.rcMonitor.left;
    rects[1] = info.rcMonitor.top;
    rects[2] = info.rcMonitor.right - info.rcMonitor.left;
    rects[3] = info.rcMonitor.bottom - info.rcMonitor.top;
    rects[4] = info.rcWork.left;
    rects[5] = info.rcWork.top;
    rects[6] = info.rcWork.right - info.rcWork.left;
    rects[7] = info.rcWork.bottom - info.rcWork.top;

    *scale = 1.0f;
    UINT dpi_x = 96, dpi_y = 96;
    typedef HRESULT (WINAPI *MonitorDpiFunc)(HMONITOR, int, UINT*, UINT*);
    MonitorDpiFunc monitor_dpi = (MonitorDpiFunc)ng_windows_api("shcore.dll", "GetDpiForMonitor");
    if (monitor_dpi && monitor_dpi(monitor, MDT_EFFECTIVE_DPI, &dpi_x, &dpi_y) == S_OK && dpi_x > 0) {
        *scale = (float)dpi_x / 96.0f;
    }

    *millihertz = refresh_of(info.szDevice);

    /* the monitor's own name hangs off its adapter name */
    if (name && name_cap > 0) {
        name[0] = 0;
        DISPLAY_DEVICEW device;
        device.cb = sizeof device;
        if (EnumDisplayDevicesW(info.szDevice, 0, &device, 0)) {
            WideCharToMultiByte(CP_UTF8, 0, device.DeviceString, -1, name, name_cap, NULL, NULL);
            name[name_cap - 1] = 0;
        }
    }
    return (info.dwFlags & MONITORINFOF_PRIMARY) ? 1 : 0;
}
