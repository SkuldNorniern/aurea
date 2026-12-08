#ifndef AUREA_WINDOWS_PEN_H
#define AUREA_WINDOWS_PEN_H

#include <windows.h>

#define AUREA_PEN_HOVER 0
#define AUREA_PEN_DOWN 1
#define AUREA_PEN_MOVE 2
#define AUREA_PEN_UP 3
#define AUREA_PEN_CANCEL 5

#define AUREA_PEN_ERASER 1u
#define AUREA_PEN_BARREL 2u
#define AUREA_PEN_WINTAB 4u

#define AUREA_PEN_MODE_AUTO 0
#define AUREA_PEN_MODE_SYSTEM 1
#define AUREA_PEN_MODE_WINTAB 2

/* Reports a pen's WM_POINTERDOWN, WM_POINTERUPDATE or WM_POINTERUP to root's window as pen samples, positions in root's client area. */
void ng_windows_pen_message(HWND root, UINT msg, WPARAM wParam);
/* WM_POINTERCAPTURECHANGED: the system took the pen, so a stroke it was drawing is dropped. */
void ng_windows_pen_capture_lost(HWND root, WPARAM wParam);
/* Pointer bits for a mouse message Windows made from the pen. */
unsigned int ng_windows_pen_bits(void);
/* WM_TABLET_QUERYSYSTEMGESTURESTATUS: 1 with `status` set when the pen answers it. */
int ng_windows_pen_query_gestures(LRESULT* status);
int ng_windows_pen_mode(void);
void ng_windows_pen_set_mode(int mode);
/* Whether Windows Ink is sending the pen, so wintab stays quiet. */
int ng_windows_pen_ink_live(void);

/* The wintab context is the app's, open while it is in the background; activating a window puts it on top. */
void ng_windows_wintab_activate(HWND root, int active);
void ng_windows_wintab_destroyed(HWND root);
void ng_windows_wintab_sync(void);
/* Open in bit 0, packets lately in bit 1, the last failure in the bits above 8: 0 none, 1 no driver,
   2 the context would not open, 3 no pressure axis. */
unsigned int ng_windows_wintab_status(void);
int ng_windows_wintab_recent(void);
/* A value in an axis range as 0 to 1, or negative when the axis has no range. */
float ng_windows_wintab_axis(LONG min, LONG max, LONG value);
/* Whether a Windows Ink pen message is sent on, given the pen mode, whether Ink is live, whether
   this message is a press and whether wintab is sending. Auto leaves Ink's hover and moves to
   wintab until Ink has pressed. */
int ng_windows_pen_ink_takes(int mode, int live, int pressed, int wintab_recent);
/* Drops a wintab stroke in progress, when Windows Ink starts sending the pen. */
void ng_windows_wintab_yield(void);
/* WT_PACKET, WT_CTXOVERLAP and WT_PROXIMITY go to the context; the pen-related messages retry one that failed to open. */
void ng_windows_wintab_message(HWND root, UINT msg, WPARAM wParam, LPARAM lParam);

#endif
