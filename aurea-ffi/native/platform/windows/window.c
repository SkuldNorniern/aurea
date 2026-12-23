#include "window.h"
#include "occlusion.h"
#include "monitor.h"
#include "drop.h"
#include "gesture.h"
#include "raw.h"
#include "elements/common.h"
#include "utils.h"
#include "window_state.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"
#include <windows.h>
#include <shellscalingapi.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>

static void ng_windows_set_client_size(HWND hwnd, int width, int height, UINT flags) {
    RECT outer;
    RECT client;
    if (!GetWindowRect(hwnd, &outer) || !GetClientRect(hwnd, &client)) return;
    int frame_w = (outer.right - outer.left) - (client.right - client.left);
    int frame_h = (outer.bottom - outer.top) - (client.bottom - client.top);
    int dpi = (int)ng_windows_dpi(hwnd);
    if (dpi <= 0) dpi = 96;
    int w = (int)(((long long)width * dpi) / 96);
    int h = (int)(((long long)height * dpi) / 96);
    SetWindowPos(hwnd, NULL, 0, 0, w + frame_w, h + frame_h,
        flags | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
}

static int ng_windows_unscale(HWND hwnd, int device) {
    long long dpi = (long long)ng_windows_dpi(hwnd);
    if (dpi <= 0) dpi = 96;
    if (device <= 0) return 0;
    return (int)(((long long)device * 96 + dpi - 1) / dpi);
}
/* A window asked bigger than its monitor's work area would hide its own edges. */
static void ng_windows_fit_work_area(HWND hwnd) {
    MONITORINFO info = {sizeof(info)};
    RECT r;
    if (!GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &info) ||
        !GetWindowRect(hwnd, &r)) {
        return;
    }
    RECT work = info.rcWork;
    int w = r.right - r.left, h = r.bottom - r.top;
    if (w > work.right - work.left) w = work.right - work.left;
    if (h > work.bottom - work.top) h = work.bottom - work.top;
    int x = r.left, y = r.top;
    if (x + w > work.right) x = work.right - w;
    if (y + h > work.bottom) y = work.bottom - h;
    if (x < work.left) x = work.left;
    if (y < work.top) y = work.top;
    if (x != r.left || y != r.top || w != r.right - r.left || h != r.bottom - r.top) {
        SetWindowPos(hwnd, NULL, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

#define AUREA_WINDOW_NORMAL  0
#define AUREA_WINDOW_POPUP   1
#define AUREA_WINDOW_TOOL    2
#define AUREA_WINDOW_UTILITY 3
#define AUREA_WINDOW_SHEET   4
#define AUREA_WINDOW_DIALOG  5

static int window_styles_for(int window_type, DWORD* style, DWORD* ex_style) {
    switch (window_type) {
        case AUREA_WINDOW_NORMAL:
            *style = WS_OVERLAPPEDWINDOW;
            *ex_style = 0;
            return 1;
        case AUREA_WINDOW_POPUP:
            *style = WS_POPUP;
            *ex_style = WS_EX_TOPMOST;
            return 1;
        case AUREA_WINDOW_TOOL:
        case AUREA_WINDOW_UTILITY:
            *style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME;
            *ex_style = WS_EX_TOOLWINDOW;
            return 1;
        case AUREA_WINDOW_DIALOG:
            *style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
            *ex_style = WS_EX_DLGMODALFRAME;
            return 1;
        case AUREA_WINDOW_SHEET:
            *style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
            *ex_style = WS_EX_DLGMODALFRAME;
            return 1;
        default:
            return 0;
    }
}

/* Makes a hidden window of the given type; `owner` makes it a sheet over that window. */
static HWND create_hidden(const char* title, int width, int height, int window_type, HWND owner) {
    DWORD style = 0;
    DWORD ex_style = 0;
    if (!window_styles_for(window_type, &style, &ex_style)) {
        return NULL;
    }

    wchar_t* wide_title = ng_windows_utf8_to_wide(title);
    if (!wide_title) return NULL;

    HWND hwnd = CreateWindowExW(
        ex_style,
        ng_windows_get_class_name(),
        wide_title,
        style,
        CW_USEDEFAULT, CW_USEDEFAULT,
        width, height,
        owner,
        NULL,
        GetModuleHandleA(NULL),
        NULL
    );
    free(wide_title);
    if (!hwnd) return NULL;

    ng_windows_set_client_size(hwnd, width, height, 0);
    ng_windows_fit_work_area(hwnd);
    ng_windows_accept_drops(hwnd);
    ng_windows_enable_gestures(hwnd);
    return hwnd;
}

NGHandle ng_windows_create_window_with_type(const char* title, int width, int height, int window_type) {
    if (!title) return NULL;

    HWND hwnd = create_hidden(title, width, height, window_type, NULL);
    if (hwnd) {
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetFocus(hwnd);
    }

    return (NGHandle)hwnd;
}

/* Input goes to a sheet while it shows, and back to its owner once it hides or goes. */
static void sheet_block(HWND hwnd) {
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w || !w->sheet_owner || !IsWindow(w->sheet_owner) || w->sheet_blocking) return;
    NGWindow* owner = ng_windows_window_state(w->sheet_owner);
    if (!owner) return;
    w->sheet_blocking = TRUE;
    owner->sheets_blocking++;
    EnableWindow(w->sheet_owner, FALSE);
}

/* The owner comes back once no sheet over it is shown. */
void ng_windows_sheet_release(void* window) {
    HWND hwnd = (HWND)window;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w || !w->sheet_blocking || !IsWindow(w->sheet_owner)) return;
    HWND owner = w->sheet_owner;
    /* Still in front while it hides or goes, so the owner takes the focus rather than another app. */
    BOOL was_front = GetForegroundWindow() == hwnd;
    w->sheet_blocking = FALSE;
    NGWindow* state = ng_windows_window_state(owner);
    if (state && state->sheets_blocking > 0) state->sheets_blocking--;
    if (state && state->sheets_blocking > 0) return;
    EnableWindow(owner, TRUE);
    if (was_front) SetForegroundWindow(owner);
}

NGHandle ng_windows_create_sheet(NGHandle parent, const char* title, int width, int height) {
    HWND owner = (HWND)parent;
    if (!title || !owner || !IsWindow(owner) || !ng_windows_window_state(owner)) return NULL;

    HWND hwnd = create_hidden(title, width, height, AUREA_WINDOW_SHEET, owner);
    if (!hwnd) return NULL;
    ng_windows_window_state(hwnd)->sheet_owner = owner;

    RECT o, s;
    if (GetWindowRect(owner, &o) && GetWindowRect(hwnd, &s)) {
        int x = o.left + ((o.right - o.left) - (s.right - s.left)) / 2;
        int y = o.top + ((o.bottom - o.top) - (s.bottom - s.top)) / 2;
        SetWindowPos(hwnd, NULL, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    ng_windows_fit_work_area(hwnd);

    ShowWindow(hwnd, SW_SHOW);
    sheet_block(hwnd);
    UpdateWindow(hwnd);
    SetFocus(hwnd);
    return (NGHandle)hwnd;
}

NGHandle ng_windows_create_window(const char* title, int width, int height) {
    return ng_windows_create_window_with_type(title, width, height, AUREA_WINDOW_NORMAL);
}

float ng_windows_get_scale_factor(NGHandle window) {
    if (!window) return 1.0f;
    HWND hwnd = (HWND)window;
    UINT forced = ng_windows_dpi_override(hwnd);
    if (forced) return (float)forced / 96.0f;

    typedef UINT (WINAPI *GetDpiForWindowFunc)(HWND);
    static GetDpiForWindowFunc getDpiForWindow = NULL;
    static BOOL looked_up = FALSE;
    if (!looked_up) {
        HMODULE user32 = GetModuleHandleA("user32.dll");
        if (user32) {
            getDpiForWindow = (GetDpiForWindowFunc)GetProcAddress(user32, "GetDpiForWindow");
        }
        looked_up = TRUE;
    }
    if (getDpiForWindow) {
        UINT dpi = getDpiForWindow(hwnd);
        if (dpi > 0) {
            return (float)dpi / 96.0f;
        }
    }
    
    HMONITOR monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    if (monitor) {
        UINT dpiX = 96;
        UINT dpiY = 96;
        typedef HRESULT (WINAPI *MonitorDpiFunc)(HMONITOR, int, UINT*, UINT*);
        MonitorDpiFunc monitor_dpi = (MonitorDpiFunc)ng_windows_api("shcore.dll", "GetDpiForMonitor");
        if (monitor_dpi && monitor_dpi(monitor, MDT_EFFECTIVE_DPI, &dpiX, &dpiY) == S_OK) {
            return (float)dpiX / 96.0f;
        }
    }
    return 1.0f;
}

void ng_windows_window_set_scale_factor_callback(NGHandle window, ScaleFactorCallback callback) {
    if (!window) return;
    HWND hwnd = (HWND)window;
    
    typedef BOOL (WINAPI *EnableNonClientDpiScalingFunc)(HWND);
    HMODULE user32 = GetModuleHandleA("user32.dll");
    if (user32) {
        EnableNonClientDpiScalingFunc enableNonClientDpiScaling = 
            (EnableNonClientDpiScalingFunc)GetProcAddress(user32, "EnableNonClientDpiScaling");
        if (enableNonClientDpiScaling) {
            enableNonClientDpiScaling(hwnd);
        }
    }
    
    ng_windows_register_scale_callback(hwnd, callback);
}

void ng_windows_window_set_lifecycle_callback(NGHandle window) {
    if (!window) return;
    HWND hwnd = (HWND)window;
    ng_windows_register_lifecycle_callback(hwnd);
}

void ng_windows_destroy_window(NGHandle handle) {
    if (!handle) return;
    HWND hwnd = (HWND)handle;
    NGWindow* w = ng_windows_window_state(hwnd);
    HICON icon = w ? w->icon : NULL;
    HICON small_icon = w ? w->small_icon : NULL;
    if (w) w->icon = w->small_icon = NULL;
    SendMessageA(hwnd, WM_SETICON, ICON_BIG, 0);
    SendMessageA(hwnd, WM_SETICON, ICON_SMALL, 0);
    if (icon) DestroyIcon(icon);
    if (small_icon) DestroyIcon(small_icon);
    ng_windows_release_window_input(hwnd);
    SetMenu(hwnd, NULL); /* the MenuBar destroys its menu; DestroyWindow would too */
    DestroyWindow(hwnd);
}

void ng_windows_destroy_element(NGHandle element) {
    if (!element) return;
    HWND hwnd = (HWND)element;
    if (!IsWindow(hwnd)) return;
    DestroyWindow(hwnd);
}

int ng_windows_detach_element(NGHandle element) {
    if (!element) return NG_ERROR_INVALID_HANDLE;
    HWND hwnd = (HWND)element;
    if (!IsWindow(hwnd)) return NG_ERROR_INVALID_HANDLE;
    ShowWindow(hwnd, SW_HIDE);
    if (!SetParent(hwnd, NULL)) return NG_ERROR_PLATFORM_SPECIFIC;
    return NG_SUCCESS;
}


/* How far workspace coordinates sit from screen ones on `monitor`. */
static POINT ng_windows_workspace_offset(HWND hwnd, HMONITOR monitor) {
    POINT offset = {0, 0};
    if (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW) return offset;
    MONITORINFO info = {sizeof info};
    if (GetMonitorInfoW(monitor, &info)) {
        offset.x = info.rcWork.left - info.rcMonitor.left;
        offset.y = info.rcWork.top - info.rcMonitor.top;
    }
    return offset;
}

int ng_windows_window_refresh_rate(NGHandle window) {
    HWND hwnd = (HWND)window;
    if (!hwnd) return 0;
    MONITORINFOEXW info;
    info.cbSize = sizeof info;
    if (!GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), (MONITORINFO*)&info)) return 0;
    DEVMODEW mode = {0};
    mode.dmSize = sizeof mode;
    if (!EnumDisplaySettingsW(info.szDevice, ENUM_CURRENT_SETTINGS, &mode)) return 0;
    /* 0 and 1 mean the hardware default */
    return mode.dmDisplayFrequency > 1 ? (int)mode.dmDisplayFrequency * 1000 : 0;
}

int ng_windows_window_request_attention(NGHandle window, int critical) {
    HWND hwnd = (HWND)window;
    if (!hwnd || !IsWindow(hwnd)) return NG_ERROR_INVALID_HANDLE;
    if (GetForegroundWindow() == hwnd) return NG_SUCCESS;
    /* a few flashes, or the caption too until the window comes to the front when critical */
    FLASHWINFO flash = {sizeof flash, hwnd, critical ? FLASHW_ALL | FLASHW_TIMERNOFG : FLASHW_TRAY,
                        critical ? 0 : 3, 0};
    FlashWindowEx(&flash);
    return NG_SUCCESS;
}

NGHandle ng_windows_window_under_pointer(double* x, double* y) {
    POINT at;
    if (!x || !y || !GetCursorPos(&at)) return NULL;
    HWND under = WindowFromPoint(at);
    HWND window = under ? ng_windows_root_window(under) : NULL;
    if (!window || !ScreenToClient(window, &at)) return NULL;
    *x = ng_windows_logical(window, at.x);
    *y = ng_windows_logical(window, at.y);
    return (NGHandle)window;
}

int ng_windows_window_get_placement(NGHandle window, int* rect) {
    HWND hwnd = (HWND)window;
    if (!hwnd || !IsWindow(hwnd) || !rect) return NG_ERROR_INVALID_HANDLE;
    WINDOWPLACEMENT wp = {sizeof wp};
    if (!GetWindowPlacement(hwnd, &wp)) return NG_ERROR_PLATFORM_SPECIFIC;
    NGWindow* state = ng_windows_window_state(hwnd);
    /* a fullscreen window gives the place it left */
    if (state && state->fullscreen) wp = state->fullscreen_placement;
    RECT r = wp.rcNormalPosition;
    /* the rect is relative to the work area of the monitor the window is on */
    POINT offset = ng_windows_workspace_offset(hwnd, MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
    rect[0] = r.left + offset.x;
    rect[1] = r.top + offset.y;
    rect[2] = r.right - r.left;
    rect[3] = r.bottom - r.top;
    BOOL minimized = IsIconic(hwnd);
    BOOL maximized = minimized ? (wp.flags & WPF_RESTORETOMAXIMIZED) != 0 : IsZoomed(hwnd);
    if (state && state->fullscreen) {
        maximized = wp.showCmd == SW_SHOWMAXIMIZED || (wp.flags & WPF_RESTORETOMAXIMIZED) != 0;
    }
    NGWindow* w = state;
    if (!IsWindowVisible(hwnd) && w && w->maximize_on_show) maximized = TRUE;
    return (maximized ? 1 : 0) | (minimized ? 2 : 0);
}

int ng_windows_window_set_placement(NGHandle window, const int* rect, int maximized) {
    HWND hwnd = (HWND)window;
    if (!hwnd || !IsWindow(hwnd) || !rect) return NG_ERROR_INVALID_HANDLE;
    if (rect[2] <= 0 || rect[3] <= 0) return NG_ERROR_INVALID_PARAMETER;
    RECT r = {rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]};
    POINT offset = ng_windows_workspace_offset(hwnd, MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST));
    OffsetRect(&r, -offset.x, -offset.y);
    BOOL visible = IsWindowVisible(hwnd);
    NGWindow* state = ng_windows_window_state(hwnd);
    if (state && state->fullscreen) {
        /* applies on leaving */
        state->fullscreen_placement.rcNormalPosition = r;
        state->fullscreen_placement.showCmd = maximized ? SW_SHOWMAXIMIZED : SW_SHOWNORMAL;
        return NG_SUCCESS;
    }
    WINDOWPLACEMENT wp = {sizeof wp};
    GetWindowPlacement(hwnd, &wp);
    wp.flags = 0;
    wp.rcNormalPosition = r;
    /* a hidden window stays hidden and maximizes when shown */
    wp.showCmd = !visible ? SW_HIDE : maximized ? SW_SHOWMAXIMIZED : SW_SHOWNORMAL;
    /* Windows moves a rect that would be off every screen back onto one */
    if (!SetWindowPlacement(hwnd, &wp)) return NG_ERROR_PLATFORM_SPECIFIC;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (w) w->maximize_on_show = !visible && maximized;
    return NG_SUCCESS;
}

/* Tells Rust the fullscreen state may have changed. */
static void ng_windows_fullscreen_changed(HWND hwnd, NGWindow* w) {
    if (w->lifecycle) ng_invoke_lifecycle_callback((void*)hwnd, 16);
}

static int ng_windows_fill_monitor(HWND hwnd, HMONITOR monitor) {
    MONITORINFO info = {sizeof info};
    if (!GetMonitorInfoW(monitor, &info)) return NG_ERROR_PLATFORM_SPECIFIC;
    RECT r = info.rcMonitor;
    if (!SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top,
                      SWP_NOOWNERZORDER | SWP_FRAMECHANGED)) {
        return NG_ERROR_PLATFORM_SPECIFIC;
    }
    return NG_SUCCESS;
}

/* A borderless window over the whole monitor; leaving puts back the frame, the menu and the place. */
int ng_windows_window_set_fullscreen(NGHandle window, int on, int monitor) {
    HWND hwnd = (HWND)window;
    if (!hwnd || !IsWindow(hwnd)) return NG_ERROR_INVALID_HANDLE;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w) return NG_ERROR_INVALID_HANDLE;
    if (on) {
        HMONITOR target = monitor >= 0 ? ng_windows_monitor_at(monitor)
                                       : MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if (!target) return NG_ERROR_INVALID_PARAMETER;
        BOOL entering = !w->fullscreen;
        if (entering) {
            w->fullscreen_placement.length = sizeof w->fullscreen_placement;
            if (!GetWindowPlacement(hwnd, &w->fullscreen_placement)) return NG_ERROR_PLATFORM_SPECIFIC;
            BOOL visible = IsWindowVisible(hwnd);
            BOOL maximized = IsIconic(hwnd)
                ? (w->fullscreen_placement.flags & WPF_RESTORETOMAXIMIZED) != 0
                : IsZoomed(hwnd);
            /* the placement keeps only normal or maximized; leaving decides shown or hidden */
            w->fullscreen_placement.flags = 0;
            w->fullscreen_placement.showCmd = maximized ? SW_SHOWMAXIMIZED : SW_SHOWNORMAL;
            /* restore first so the style read below holds no minimized or maximized bit */
            if (visible && (IsZoomed(hwnd) || IsIconic(hwnd))) ShowWindow(hwnd, SW_SHOWNORMAL);
            w->fullscreen_style = GetWindowLongPtrW(hwnd, GWL_STYLE) & ~(LONG_PTR)(WS_MINIMIZE | WS_MAXIMIZE);
            w->fullscreen_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            w->fullscreen_menu = GetMenu(hwnd);
            w->fullscreen = TRUE;
            SetWindowLongPtrW(hwnd, GWL_STYLE,
                w->fullscreen_style & ~(LONG_PTR)(WS_CAPTION | WS_THICKFRAME));
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE,
                w->fullscreen_ex_style & ~(LONG_PTR)(WS_EX_DLGMODALFRAME | WS_EX_WINDOWEDGE |
                                                      WS_EX_CLIENTEDGE | WS_EX_STATICEDGE));
            if (w->fullscreen_menu) SetMenu(hwnd, NULL);
        }
        int result = ng_windows_fill_monitor(hwnd, target);
        if (entering) ng_windows_fullscreen_changed(hwnd, w);
        return result;
    }
    if (!w->fullscreen) return NG_SUCCESS;
    w->fullscreen = FALSE;
    /* the frame comes back; shown, minimized, maximized and disabled stay as they are now */
    const LONG_PTR state_bits = WS_VISIBLE | WS_MINIMIZE | WS_MAXIMIZE | WS_DISABLED;
    LONG_PTR now_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
    BOOL hidden = !(now_style & WS_VISIBLE);
    SetWindowLongPtrW(hwnd, GWL_STYLE, (w->fullscreen_style & ~state_bits) | (now_style & state_bits));
    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, w->fullscreen_ex_style);
    if (w->fullscreen_menu && IsMenu(w->fullscreen_menu)) SetMenu(hwnd, w->fullscreen_menu);
    w->fullscreen_menu = NULL;
    SetWindowPos(hwnd, NULL, 0, 0, 0, 0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    BOOL maximized = w->fullscreen_placement.showCmd == SW_SHOWMAXIMIZED;
    WINDOWPLACEMENT back = w->fullscreen_placement;
    if (hidden) back.showCmd = SW_HIDE;
    SetWindowPlacement(hwnd, &back);
    if (hidden) w->maximize_on_show = maximized;
    ng_windows_fullscreen_changed(hwnd, w);
    return NG_SUCCESS;
}

int ng_windows_window_is_fullscreen(NGHandle window) {
    HWND hwnd = (HWND)window;
    if (!hwnd || !IsWindow(hwnd)) return NG_ERROR_INVALID_HANDLE;
    NGWindow* w = ng_windows_window_state(hwnd);
    return w && w->fullscreen ? 1 : 0;
}

int ng_windows_window_monitor(NGHandle window) {
    HWND hwnd = (HWND)window;
    if (!hwnd || !IsWindow(hwnd)) return NG_ERROR_INVALID_HANDLE;
    int index = ng_windows_monitor_index(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
    return index >= 0 ? index : NG_ERROR_PLATFORM_SPECIFIC;
}

/* Centered in the monitor's work area, the size cut to fit it. */
int ng_windows_window_move_to_monitor(NGHandle window, int monitor) {
    HWND hwnd = (HWND)window;
    if (!hwnd || !IsWindow(hwnd)) return NG_ERROR_INVALID_HANDLE;
    HMONITOR target = ng_windows_monitor_at(monitor);
    if (!target) return NG_ERROR_INVALID_PARAMETER;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (w && w->fullscreen) return ng_windows_fill_monitor(hwnd, target);
    MONITORINFO info = {sizeof info};
    RECT r;
    if (!GetMonitorInfoW(target, &info) || !GetWindowRect(hwnd, &r)) return NG_ERROR_PLATFORM_SPECIFIC;
    if (IsZoomed(hwnd) || IsIconic(hwnd)) ShowWindow(hwnd, SW_SHOWNORMAL);
    GetWindowRect(hwnd, &r);
    RECT work = info.rcWork;
    int width = r.right - r.left, height = r.bottom - r.top;
    if (width > work.right - work.left) width = work.right - work.left;
    if (height > work.bottom - work.top) height = work.bottom - work.top;
    int x = work.left + (work.right - work.left - width) / 2;
    int y = work.top + (work.bottom - work.top - height) / 2;
    if (!SetWindowPos(hwnd, NULL, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE)) {
        return NG_ERROR_PLATFORM_SPECIFIC;
    }
    return NG_SUCCESS;
}

void ng_windows_window_focus(NGHandle window) {
    if (!window) return;
    HWND hwnd = (HWND)window;
    if (IsIconic(hwnd)) ShowWindow(hwnd, SW_RESTORE);
    /* the system only lets the app the user is in take the foreground; otherwise ask for a look. */
    if (!SetForegroundWindow(hwnd)) FlashWindow(hwnd, TRUE);
}

void ng_windows_window_show(NGHandle window) {
    if (!window) return;
    HWND hwnd = (HWND)window;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (w && w->maximize_on_show) {
        w->maximize_on_show = FALSE;
        ShowWindow(hwnd, SW_SHOWMAXIMIZED);
    } else {
        ShowWindow(hwnd, IsIconic(hwnd) ? SW_RESTORE : SW_SHOW);
    }
    SetForegroundWindow(hwnd);
    UpdateWindow(hwnd);
    sheet_block(hwnd);
}

void ng_windows_window_hide(NGHandle window) {
    if (!window) return;
    ng_windows_sheet_release(window);
    ShowWindow((HWND)window, SW_HIDE);
}

int ng_windows_window_is_visible(NGHandle window) {
    if (!window) return 0;
    return IsWindowVisible((HWND)window) ? 1 : 0;
}

int ng_windows_window_occlusion(NGHandle window) {
    return ng_windows_occlusion_of((HWND)window);
}

NGHandle ng_windows_window_get_content_view(NGHandle window) {
    return window;
}

int ng_windows_set_window_content(NGHandle window_handle, NGHandle content_handle) {
    if (!window_handle || !content_handle) return NG_ERROR_INVALID_HANDLE;
    HWND window = (HWND)window_handle;
    HWND content = (HWND)content_handle;

    SetParent(content, window);
    LONG_PTR style = GetWindowLongPtrA(content, GWL_STYLE);
    SetWindowLongPtrA(content, GWL_STYLE, style | WS_CHILD | WS_VISIBLE);
    NGWindow* state = ng_windows_window_state(window);
    if (state) state->content = content;
    if (!is_box(content) && !SendMessageA(content, WM_GETFONT, 0, 0)) {
        ng_windows_set_font(content, ng_windows_ui_font(window), FALSE, TRUE);
    }
    ShowWindow(content, SW_SHOWNA);

    /* fonts and spacing for the window's dpi first, then the content fills the client area,
       which already sits below the menu bar */
    ng_windows_refresh_dpi(window);
    ng_windows_fit_content(window);
    if (GetMenu(window)) DrawMenuBar(window);
    SetFocus(window);
    return NG_SUCCESS;
}

void ng_windows_window_set_title(NGHandle window, const char* title) {
    if (!window || !title) return;
    wchar_t* wide = ng_windows_utf8_to_wide(title);
    if (!wide) return;
    SetWindowTextW((HWND)window, wide);
    free(wide);
}

static HICON image_handle(
    const unsigned char* rgba,
    unsigned int width,
    unsigned int height, BOOL is_icon, unsigned int hot_x, unsigned int hot_y
) {
    if (!rgba || width == 0 || height == 0 || width > INT_MAX || height > INT_MAX) {
        return NULL;
    }

    BITMAPV5HEADER header = {0};
    header.bV5Size = sizeof(header);
    header.bV5Width = (LONG)width;
    header.bV5Height = -(LONG)height;
    header.bV5Planes = 1;
    header.bV5BitCount = 32;
    header.bV5Compression = BI_BITFIELDS;
    header.bV5RedMask = 0x00ff0000;
    header.bV5GreenMask = 0x0000ff00;
    header.bV5BlueMask = 0x000000ff;
    header.bV5AlphaMask = 0xff000000;

    void* dib_pixels = NULL;
    HDC dc = GetDC(NULL);
    HBITMAP color = CreateDIBSection(
        dc,
        (BITMAPINFO*)&header,
        DIB_RGB_COLORS,
        &dib_pixels,
        NULL,
        0
    );
    ReleaseDC(NULL, dc);
    if (!color || !dib_pixels) {
        if (color) DeleteObject(color);
        return NULL;
    }

    unsigned char* bgra = (unsigned char*)dib_pixels;
    size_t pixel_count = (size_t)width * (size_t)height;
    for (size_t i = 0; i < pixel_count; ++i) {
        bgra[i * 4] = (unsigned char)((rgba[i * 4 + 2] * rgba[i * 4 + 3] + 127) / 255);
        bgra[i * 4 + 1] = (unsigned char)((rgba[i * 4 + 1] * rgba[i * 4 + 3] + 127) / 255);
        bgra[i * 4 + 2] = (unsigned char)((rgba[i * 4] * rgba[i * 4 + 3] + 127) / 255);
        bgra[i * 4 + 3] = rgba[i * 4 + 3];
    }

    size_t mask_size = ((size_t)width + 15) / 16 * 2 * height;
    void* zeros = calloc(1, mask_size);
    HBITMAP mask = zeros ? CreateBitmap((int)width, (int)height, 1, 1, zeros) : NULL;
    free(zeros);
    if (!mask) {
        DeleteObject(color);
        return NULL;
    }

    ICONINFO info = {0};
    info.fIcon = is_icon;
    info.xHotspot = hot_x;
    info.yHotspot = hot_y;
    info.hbmColor = color;
    info.hbmMask = mask;
    HICON icon = CreateIconIndirect(&info);
    DeleteObject(mask);
    DeleteObject(color);
    return icon;
}

HICON ng_windows_icon_from_rgba(const unsigned char* rgba, unsigned int width, unsigned int height) {
    return image_handle(rgba, width, height, TRUE, 0, 0);
}

int ng_windows_window_set_icon_rgba(
    NGHandle window,
    const unsigned char* rgba,
    unsigned int width,
    unsigned int height
) {
    if (!window || !rgba || width == 0 || height == 0 ||
        width > INT_MAX || height > INT_MAX) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    HICON icon = ng_windows_icon_from_rgba(rgba, width, height);
    if (!icon) return NG_ERROR_PLATFORM_SPECIFIC;

    HWND hwnd = (HWND)window;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w) {
        DestroyIcon(icon);
        return NG_ERROR_INVALID_HANDLE;
    }
    HICON previous = w->icon;
    w->icon = icon;
    SendMessageA(hwnd, WM_SETICON, ICON_BIG, (LPARAM)icon);
    SendMessageA(hwnd, WM_SETICON, ICON_SMALL, (LPARAM)icon);
    if (previous) DestroyIcon(previous);
    return NG_SUCCESS;
}

/* Gives the title bar its own pixels; the big icon stays as set_icon_rgba left it. */
int ng_windows_window_set_small_icon_rgba(
    NGHandle window,
    const unsigned char* rgba,
    unsigned int width,
    unsigned int height
) {
    if (!window || !rgba || width == 0 || height == 0 ||
        width > INT_MAX || height > INT_MAX) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    HICON icon = ng_windows_icon_from_rgba(rgba, width, height);
    if (!icon) return NG_ERROR_PLATFORM_SPECIFIC;
    HWND hwnd = (HWND)window;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w) {
        DestroyIcon(icon);
        return NG_ERROR_INVALID_HANDLE;
    }
    HICON previous = w->small_icon;
    w->small_icon = icon;
    SendMessageA(hwnd, WM_SETICON, ICON_SMALL, (LPARAM)icon);
    if (previous) DestroyIcon(previous);
    return NG_SUCCESS;
}

int ng_windows_window_set_hide_on_close(NGHandle window, int hide) {
    if (!window) return NG_ERROR_INVALID_PARAMETER;
    NGWindow* w = ng_windows_window_state((HWND)window);
    if (!w) return NG_ERROR_INVALID_HANDLE;
    w->hide_on_close = hide != 0;
    return NG_SUCCESS;
}

void ng_windows_window_set_close_guard(NGHandle window, int guarded) {
    if (!window) return;
    NGWindow* w = ng_windows_window_state((HWND)window);
    if (w) w->close_guard = guarded != 0;
}

void ng_windows_window_set_size(NGHandle window, int width, int height) {
    if (!window) return;
    ng_windows_set_client_size((HWND)window, width, height, 0);
}

int ng_windows_window_set_min_size(NGHandle window, int width, int height) {
    HWND hwnd = (HWND)window;
    if (!hwnd || !IsWindow(hwnd)) return NG_ERROR_INVALID_HANDLE;
    if (width < 0 || height < 0) return NG_ERROR_INVALID_PARAMETER;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w) return NG_ERROR_INVALID_HANDLE;
    w->min_client_w = width;
    w->min_client_h = height;
    int current_w = 0, current_h = 0;
    ng_windows_window_get_size(window, &current_w, &current_h);
    if (current_w < width || current_h < height) {
        ng_windows_set_client_size(hwnd, current_w > width ? current_w : width,
                                   current_h > height ? current_h : height, 0);
    }
    return NG_SUCCESS;
}

void ng_windows_window_get_size(NGHandle window, int* width, int* height) {
    if (!window || !width || !height) return;
    HWND hwnd = (HWND)window;
    RECT rect = {0, 0, 0, 0};
    if (!GetClientRect(hwnd, &rect)) {
        *width = 0;
        *height = 0;
        return;
    }
    *width = ng_windows_unscale(hwnd, rect.right - rect.left);
    *height = ng_windows_unscale(hwnd, rect.bottom - rect.top);
}

void ng_windows_window_set_position(NGHandle window, int x, int y) {
    if (!window) return;
    HWND hwnd = (HWND)window;
    SetWindowPos(hwnd, NULL, x, y, 0, 0, SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE);
}

void ng_windows_window_get_position(NGHandle window, int* x, int* y) {
    if (!window || !x || !y) return;
    HWND hwnd = (HWND)window;
    RECT rect;
    if (GetWindowRect(hwnd, &rect)) {
        *x = rect.left;
        *y = rect.top;
    }
}

void ng_windows_window_request_close(NGHandle window) {
    if (!window) return;
    HWND hwnd = (HWND)window;
    PostMessage(hwnd, WM_CLOSE, 0, 0);
}

int ng_windows_window_is_focused(NGHandle window) {
    if (!window) return 0;
    HWND hwnd = (HWND)window;
    return (GetForegroundWindow() == hwnd) ? 1 : 0;
}

static HWND g_cursor_hidden_by = NULL;

int ng_windows_window_set_cursor_visible(NGHandle window, int visible) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    HWND hwnd = (HWND)window;
    if (visible) {
        if (g_cursor_hidden_by) {
            ShowCursor(TRUE);
            g_cursor_hidden_by = NULL;
        }
    } else if (!g_cursor_hidden_by) {
        ShowCursor(FALSE);
        g_cursor_hidden_by = hwnd;
    } else {
        g_cursor_hidden_by = hwnd;
    }
    return NG_SUCCESS;
}

void* ng_windows_window_cursor(NGHandle window) {
    NGWindow* w = ng_windows_window_state((HWND)window);
    return w && w->cursor ? (void*)w->cursor : (void*)LoadCursor(NULL, IDC_ARROW);
}

static int install_cursor(HWND hwnd, HCURSOR cursor, BOOL owned) {
    if (!cursor) return NG_ERROR_PLATFORM_SPECIFIC;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w) {
        if (owned) DestroyCursor(cursor);
        return NG_ERROR_INVALID_HANDLE;
    }
    HCURSOR previous = w->owned_cursor;
    w->cursor = cursor;
    w->owned_cursor = owned ? cursor : NULL;
    POINT pt;
    RECT client;
    if (GetCursorPos(&pt) && GetClientRect(hwnd, &client)) {
        HWND under = WindowFromPoint(pt);
        ScreenToClient(hwnd, &pt);
        if ((under == hwnd || IsChild(hwnd, under)) && PtInRect(&client, pt)) {
            SetCursor(cursor);
        }
    }
    if (previous) {
        if (GetCursor() == previous) SetCursor(cursor);
        DestroyCursor(previous);
    }
    return NG_SUCCESS;
}

int ng_windows_window_set_cursor_rgba(NGHandle window, const unsigned char* rgba, unsigned int width, unsigned int height, unsigned int hot_x, unsigned int hot_y) {
    if (!window || !rgba || hot_x >= width || hot_y >= height) return NG_ERROR_INVALID_PARAMETER;
    HCURSOR cursor = (HCURSOR)image_handle(rgba, width, height, FALSE, hot_x, hot_y);
    return install_cursor((HWND)window, cursor, TRUE);
}

int ng_windows_window_set_cursor_icon(NGHandle window, int icon) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    HWND hwnd = (HWND)window;
    LPCTSTR id;
    switch (icon) {
        case 1: id = IDC_HAND; break;
        case 2: id = IDC_IBEAM; break;
        case 3: id = IDC_CROSS; break;
        case 4: id = IDC_SIZEALL; break;
        case 5: id = IDC_SIZEWE; break;
        case 6: id = IDC_SIZENS; break;
        case 7: id = IDC_NO; break;
        case 8: id = IDC_WAIT; break;
        case 9: id = IDC_SIZENWSE; break;
        case 10: id = IDC_SIZENESW; break;
        default: id = IDC_ARROW; break;
    }
    HCURSOR cursor = LoadCursor(NULL, id);
    return install_cursor(hwnd, cursor, FALSE);
}

static HWND g_grab_holder = NULL;

static void ng_windows_clip_to_content(HWND hwnd) {
    RECT rect;
    GetClientRect(hwnd, &rect);
    POINT tl = { rect.left, rect.top };
    POINT br = { rect.right, rect.bottom };
    ClientToScreen(hwnd, &tl);
    ClientToScreen(hwnd, &br);
    rect.left = tl.x;
    rect.top = tl.y;
    rect.right = br.x;
    rect.bottom = br.y;
    ClipCursor(&rect);
}

static void ng_windows_give_up_grab(HWND hwnd) {
    if (g_grab_holder == hwnd) {
        ClipCursor(NULL);
        g_grab_holder = NULL;
    }
    ng_windows_raw_mouse_take(hwnd, 0);
}

static void ng_windows_take_grab(HWND hwnd) {
    NGWindow* w = ng_windows_window_state(hwnd);
    int mode = w ? w->grab_mode : 0;
    if (mode == 0 || IsIconic(hwnd)) return;
    if (g_grab_holder && g_grab_holder != hwnd) ng_windows_give_up_grab(g_grab_holder);
    ng_windows_clip_to_content(hwnd);
    g_grab_holder = hwnd;
    ng_windows_raw_mouse_take(hwnd, mode == 2);
}

void ng_windows_cursor_grab_activate(void* window, int active) {
    HWND hwnd = (HWND)window;
    if (active) {
        ng_windows_take_grab(hwnd);
    } else {
        ng_windows_give_up_grab(hwnd);
    }
}

void ng_windows_cursor_grab_refresh(void* window) {
    HWND hwnd = (HWND)window;
    if (g_grab_holder != hwnd) return;
    if (IsIconic(hwnd)) {
        ng_windows_give_up_grab(hwnd);
    } else {
        ng_windows_clip_to_content(hwnd);
    }
}

void ng_windows_release_window_input(void* window) {
    HWND hwnd = (HWND)window;
    ng_windows_give_up_grab(hwnd);
    NGWindow* w = ng_windows_window_state(hwnd);
    if (w) {
        HCURSOR cursor = w->owned_cursor;
        w->owned_cursor = NULL;
        w->cursor = NULL;
        w->grab_mode = 0;
        if (cursor) {
            if (GetCursor() == cursor) SetCursor(LoadCursor(NULL, IDC_ARROW));
            DestroyCursor(cursor);
        }
    }
    if (g_cursor_hidden_by == hwnd) {
        ShowCursor(TRUE);
        g_cursor_hidden_by = NULL;
    }
}

int ng_windows_window_set_cursor_grab(NGHandle window, int mode) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    HWND hwnd = (HWND)window;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w) return NG_ERROR_INVALID_HANDLE;
    w->grab_mode = mode;
    if (mode == 0) {
        ng_windows_give_up_grab(hwnd);
        return NG_SUCCESS;
    }
    if (GetActiveWindow() == hwnd) ng_windows_take_grab(hwnd);
    return NG_SUCCESS;
}

