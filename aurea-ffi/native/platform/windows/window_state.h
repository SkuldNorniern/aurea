#ifndef NATIVE_GUI_WINDOWS_WINDOW_STATE_H
#define NATIVE_GUI_WINDOWS_WINDOW_STATE_H

#include <windows.h>
#include <imm.h>
#include "common/platform_api.h"

#ifdef __cplusplus
extern "C" {
#endif

/* What Aurea keeps for one of its top-level windows, from WM_NCCREATE to WM_NCDESTROY. */
typedef struct NGWindow {
    HWND hwnd;
    struct NGWindow* next;

    ScaleFactorCallback on_scale;
    /* Rust hears this window's lifecycle events. */
    BOOL lifecycle;
    BOOL minimized;
    HMONITOR monitor;
    /* -1 until first looked at. */
    int occlusion;

    BOOL pointer_inside;
    /* A TrackMouseEvent leave is armed. */
    BOOL tracking_leave;

    /* The first half of a surrogate pair, until the second arrives. */
    wchar_t high_surrogate;
    /* An Alt key the menu bar takes, held until its key up. */
    WPARAM menu_access_key;
    /* A key a menu shortcut took, so its key up is swallowed too. */
    WPARAM menu_took_key;
    BOOL shortcut_took_syskey;

    /* The Rust window this is, by its id; 0 until set. A closed window's HWND value can come back
       for another window, so a drop checks this before it destroys anything. */
    unsigned long long owner;

    BOOL close_guard;
    BOOL hide_on_close;
    BOOL maximize_on_show;
    /* Fullscreen: what the window was before, to put back on leaving. */
    BOOL fullscreen;
    LONG_PTR fullscreen_style;
    LONG_PTR fullscreen_ex_style;
    HMENU fullscreen_menu;
    /* The menu bar is hidden on request, and the menu is kept here. */
    BOOL menu_hidden;
    HMENU hidden_menu;
    /* Alt went down on its own and may show the hidden bar; any other input clears it. */
    BOOL menu_alt;
    /* The hidden bar is showing for one menu loop. */
    BOOL menu_peek;
    WINDOWPLACEMENT fullscreen_placement;
    /* The app draws the title bar. */
    BOOL custom_bar;
    /* How thick the frame's side edges are, in physical pixels. */
    int frame_edge;
    /* The app's maximize button, left top right bottom in logical pixels; empty for none. */
    float maximize_area[4];
    /* Logical minimum client size; 0 is unset. */
    int min_client_w;
    int min_client_h;
    HWND content;
    /* The window a sheet belongs to; NULL for other windows. */
    HWND sheet_owner;
    /* Whether a shown sheet holds its owner's input, and how many shown sheets hold a window's. */
    BOOL sheet_blocking;
    int sheets_blocking;

    HICON icon;
    HICON small_icon;
    /* Shown over the content; NULL is the arrow. */
    HCURSOR cursor;
    /* A cursor made from pixels, destroyed when replaced. */
    HCURSOR owned_cursor;
    int grab_mode;

    /* The IME window's place, in physical pixels, once the app sets it. */
    BOOL ime_area_set;
    RECT ime_area;
    /* The app has heard the preedit cleared. */
    BOOL ime_cleared;
    /* The input method is detached, and the context it had to put back. */
    BOOL ime_blocked;
    HIMC ime_saved;
    /* The text around the caret and the selection in it, in UTF-16 units; NULL without any. */
    wchar_t* ime_text;
    int ime_text_length;
    int ime_text_start;
    int ime_text_end;

    /* Takes file drops once the first frame is out. */
    BOOL drops_waiting;
} NGWindow;

/* Makes and frees `hwnd`'s state; the window procedure calls these. */
NGWindow* ng_windows_window_state_create(HWND hwnd);
void ng_windows_window_state_free(HWND hwnd);
/* `hwnd`'s state, or NULL for a window that is not one of Aurea's top-level windows. */
NGWindow* ng_windows_window_state(HWND hwnd);
/* The first of every live window's state, in no set order; follow `next`. */
NGWindow* ng_windows_windows(void);
/* The Aurea window `hwnd` sits in, itself included; NULL outside one. */
HWND ng_windows_root_window(HWND hwnd);
/* Records which Rust window `hwnd` is, and tells whether `hwnd` still is that one. */
void ng_windows_window_set_owner(HWND hwnd, unsigned long long owner);
int ng_windows_window_owned_by(HWND hwnd, unsigned long long owner);

#ifdef __cplusplus
}
#endif

#endif
