/* A window whose title bar the app draws, and what a title bar does to its window. */
#include "chrome.h"
#include "utils.h"
#include "common/errors.h"
#include <windowsx.h>
#include <string.h>

/* Posted, as the menu runs a loop of its own. */
#define NG_WM_SYSTEM_MENU (WM_APP + 0x4E)

static BOOL draws_bar(const NGWindow* w) {
    return w && w->custom_bar && !w->fullscreen;
}

int ng_windows_window_set_title_bar(NGHandle window, int custom) {
    HWND hwnd = (HWND)window;
    NGWindow* w = hwnd && IsWindow(hwnd) ? ng_windows_window_state(hwnd) : NULL;
    if (!w) return NG_ERROR_INVALID_HANDLE;
    if (w->custom_bar == (custom != 0)) return NG_SUCCESS;
    w->custom_bar = custom != 0;
    BOOL moved = SetWindowPos(hwnd, NULL, 0, 0, 0, 0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    return moved ? NG_SUCCESS : NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_windows_window_set_maximize_area(NGHandle window, const float* rect) {
    HWND hwnd = (HWND)window;
    NGWindow* w = hwnd && IsWindow(hwnd) ? ng_windows_window_state(hwnd) : NULL;
    if (!w) return NG_ERROR_INVALID_HANDLE;
    memset(w->maximize_area, 0, sizeof w->maximize_area);
    if (rect) {
        w->maximize_area[0] = rect[0];
        w->maximize_area[1] = rect[1];
        w->maximize_area[2] = rect[0] + rect[2];
        w->maximize_area[3] = rect[1] + rect[3];
    }
    return NG_SUCCESS;
}

/* Only the place it goes back to is known to a hidden or fullscreen window. */
static int set_maximized(HWND hwnd, NGWindow* w, BOOL maximized) {
    if (w->fullscreen) {
        w->fullscreen_placement.showCmd = maximized ? SW_SHOWMAXIMIZED : SW_SHOWNORMAL;
    } else if (!IsWindowVisible(hwnd)) {
        w->maximize_on_show = maximized;
    } else {
        PostMessageW(hwnd, WM_SYSCOMMAND, maximized ? SC_MAXIMIZE : SC_RESTORE, 0);
    }
    return NG_SUCCESS;
}

/* Posted rather than sent: each runs a loop or sends messages back into the app. */
int ng_windows_window_command(NGHandle window, int command) {
    HWND hwnd = (HWND)window;
    NGWindow* w = hwnd && IsWindow(hwnd) ? ng_windows_window_state(hwnd) : NULL;
    if (!w) return NG_ERROR_INVALID_HANDLE;
    POINT at;
    if (!GetCursorPos(&at)) at.x = at.y = 0;
    switch (command) {
        case NG_WINDOW_MOVE:
            if (w->fullscreen) return NG_SUCCESS;
            ReleaseCapture();
            PostMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, MAKELPARAM(at.x, at.y));
            return NG_SUCCESS;
        case NG_WINDOW_MINIMIZE:
            PostMessageW(hwnd, WM_SYSCOMMAND, SC_MINIMIZE, 0);
            return NG_SUCCESS;
        case NG_WINDOW_MAXIMIZE:
            return set_maximized(hwnd, w, TRUE);
        case NG_WINDOW_RESTORE:
            return set_maximized(hwnd, w, FALSE);
        case NG_WINDOW_MENU:
            PostMessageW(hwnd, NG_WM_SYSTEM_MENU, 0, MAKELPARAM(at.x, at.y));
            return NG_SUCCESS;
        default:
            return NG_ERROR_INVALID_PARAMETER;
    }
}

static BOOL can_resize(HWND hwnd) {
    return (GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_THICKFRAME) != 0 && !IsZoomed(hwnd);
}

static int top_edge(const NGWindow* w, POINT at) {
    RECT outer;
    if (!can_resize(w->hwnd) || !GetWindowRect(w->hwnd, &outer)) return HTCLIENT;
    int edge = w->frame_edge;
    if (at.y >= outer.top + edge) return HTCLIENT;
    if (at.x < outer.left + 2 * edge) return HTTOPLEFT;
    if (at.x >= outer.right - 2 * edge) return HTTOPRIGHT;
    return HTTOP;
}

int ng_windows_chrome_hit(HWND hwnd, LPARAM point) {
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!draws_bar(w)) return HTCLIENT;
    POINT at = {GET_X_LPARAM(point), GET_Y_LPARAM(point)};
    int edge = top_edge(w, at);
    if (edge != HTCLIENT) return edge;
    ScreenToClient(hwnd, &at);
    double x = ng_windows_logical(hwnd, at.x), y = ng_windows_logical(hwnd, at.y);
    const float* area = w->maximize_area;
    BOOL inside = x >= area[0] && x < area[2] && y >= area[1] && y < area[3];
    return inside ? HTMAXBUTTON : HTCLIENT;
}

/* The side and bottom edges stay outside the content, invisible, for the shadow and resizing. The
   top one goes with the bar, but for a maximized window, whose edges are off the screen. */
static LRESULT frame_size(NGWindow* w, WPARAM wParam, LPARAM lParam) {
    RECT* rect = wParam ? &((NCCALCSIZE_PARAMS*)lParam)->rgrc[0] : (RECT*)lParam;
    LONG left = rect->left, top = rect->top;
    LRESULT result = DefWindowProcW(w->hwnd, WM_NCCALCSIZE, wParam, lParam);
    w->frame_edge = rect->left - left;
    rect->top = IsZoomed(w->hwnd) ? top + w->frame_edge : top;
    return result;
}

static void system_menu(HWND hwnd, LPARAM point) {
    HMENU menu = GetSystemMenu(hwnd, FALSE);
    if (!menu) return;
    LONG_PTR style = GetWindowLongPtrW(hwnd, GWL_STYLE);
    BOOL zoomed = IsZoomed(hwnd);
    const struct { UINT item; BOOL on; } items[] = {
        {SC_RESTORE, zoomed},
        {SC_MOVE, !zoomed},
        {SC_SIZE, !zoomed && (style & WS_THICKFRAME)},
        {SC_MINIMIZE, (style & WS_MINIMIZEBOX) != 0},
        {SC_MAXIMIZE, !zoomed && (style & WS_MAXIMIZEBOX)},
    };
    for (size_t i = 0; i < sizeof items / sizeof items[0]; i++) {
        EnableMenuItem(menu, items[i].item, MF_BYCOMMAND | (items[i].on ? MF_ENABLED : MF_GRAYED));
    }
    SetForegroundWindow(hwnd);
    UINT picked = (UINT)TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON,
        GET_X_LPARAM(point), GET_Y_LPARAM(point), 0, hwnd, NULL);
    if (picked) PostMessageW(hwnd, WM_SYSCOMMAND, picked, 0);
}

/* The mouse message a non-client one over the maximize button stands for, 0 for none. */
static UINT button_message(UINT msg) {
    switch (msg) {
        case WM_NCMOUSEMOVE: return WM_MOUSEMOVE;
        case WM_NCLBUTTONDOWN: return WM_LBUTTONDOWN;
        case WM_NCLBUTTONDBLCLK: return WM_LBUTTONDBLCLK;
        case WM_NCLBUTTONUP: return WM_LBUTTONUP;
        default: return 0;
    }
}

BOOL ng_windows_chrome_message(NGWindow* w, UINT msg, WPARAM wParam, LPARAM lParam, LRESULT* result) {
    HWND hwnd = w->hwnd;
    *result = 0;
    if (msg == NG_WM_SYSTEM_MENU) {
        system_menu(hwnd, lParam);
        return TRUE;
    }
    if (!draws_bar(w)) return FALSE;
    if (msg == WM_NCCALCSIZE) {
        *result = frame_size(w, wParam, lParam);
        return TRUE;
    }
    if (msg == WM_NCHITTEST) {
        *result = DefWindowProcW(hwnd, msg, wParam, lParam);
        if (*result == HTCLIENT) *result = ng_windows_chrome_hit(hwnd, lParam);
        return TRUE;
    }
    UINT plain = button_message(msg);
    if (!plain || wParam != HTMAXBUTTON) return FALSE;
    /* the app draws this button, so it hears the mouse over it like over any other */
    POINT at = {GET_X_LPARAM(lParam), GET_Y_LPARAM(lParam)};
    ScreenToClient(hwnd, &at);
    WPARAM held = plain == WM_LBUTTONDOWN || plain == WM_LBUTTONDBLCLK ? MK_LBUTTON : 0;
    SendMessageW(hwnd, plain, held, MAKELPARAM(at.x, at.y));
    return msg != WM_NCMOUSEMOVE;
}
