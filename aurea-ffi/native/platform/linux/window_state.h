#ifndef AUREA_LINUX_WINDOW_STATE_H
#define AUREA_LINUX_WINDOW_STATE_H

#include "common/platform_api.h"
#include <gtk/gtk.h>

/* What a gesture of the pointer has built up so far on a window. */
typedef struct {
    unsigned int held;
    guint last_button;
    guint32 last_time;
    double last_x;
    double last_y;
    int count;
} NgLinuxPointer;

/* The last pointer event a window handled; a repeat of it is dropped. */
typedef struct {
    gboolean valid;
    GdkEventType type;
    guint32 time;
    guint button;
    double x;
    double y;
} NgLinuxLastEvent;

/* What Aurea keeps for one GTK window; freed with the window. */
typedef struct {
    ScaleFactorCallback on_scale;
    gboolean lifecycle;
    gboolean close_guard;
    gboolean hide_on_close;
    /* The frame's place and size as last reported. */
    int x, y, width, height;
    /* The rect kept while not maximized, tiled, fullscreen or iconified. */
    int restored[4];
    gboolean has_restored;
    /* Set by set_placement until a configure ends it; an older configure must not record its own
       size as the restored one. */
    gboolean placement_pending;
    /* A configure has come since the window was made; on Wayland none may attach a buffer before. */
    gboolean configured;
    /* the size asked for (-1 width: asked before show, any configure ends it), the size before
       the ask, and the monotonic time after which the compositor is taken to have answered */
    int pending_width, pending_height;
    int pending_from_width, pending_from_height;
    gint64 pending_deadline;
    /* how many more times a window back at the size before the ask is asked again, and the timer */
    int reasserts;
    guint reassert_timer;
    /* the app wants fullscreen; a watch that asks again stops once this is FALSE */
    gboolean fullscreen_wanted;
    /* a fullscreen asked again: its leave and re-enter are not told to the app */
    gboolean fullscreen_retry;
    /* A set_placement asked for a maximized window, which no state event or answered configure
       has shown yet: the rect is the restored one, and the window's own is not. */
    gboolean pending_maximize;
    /* Whether the window was maximized under its fullscreen; some X11 window managers drop that
       state meanwhile and bring it back on leaving. */
    gboolean maximized_below_fullscreen;
    /* A placement held back while the window is fullscreen: the window manager ignores a move or
       resize now, or shrinks the window under a fullscreen state, and it is made on leaving. */
    gboolean later;
    int later_rect[4];
    gboolean later_maximize;
    GtkWidget* main_vbox;
    /* The app draws the title bar, so the window's edges are ours to resize by. */
    gboolean custom_bar;
    /* One more than the GdkWindowEdge the pointer is on, 0 for none, and the cursor the app set. */
    int edge;
    GdkCursor* cursor;
    /* Where the pointer last was, for relative motion while grabbed. */
    int grab_mode;
    gboolean mouse_known;
    double mouse_x, mouse_y;
    /* A key a menu shortcut took, so its release is swallowed too. */
    guint menu_took_key;
    NgLinuxPointer pointer;
    NgLinuxLastEvent last;
    /* The file drag over the window: where it is, and whether it is being dropped. */
    gboolean drag_drop;
    int drag_x, drag_y;
    /* As last told, visible at first. */
    int occlusion;
    GtkGesture* zoom;
    GtkGesture* rotate;
} NgLinuxWindow;

/* The state of a GTK window, made on first use. */
NgLinuxWindow* ng_linux_window_state(GtkWidget* window);
/* The state of a GTK window, or NULL when it has none. */
NgLinuxWindow* ng_linux_window_find(GtkWidget* window);
/* The NG_MOD_* bits for a GDK modifier state. */
unsigned int ng_linux_modifiers(GdkModifierType state);
/* Seconds since the event happened. */
double ng_linux_event_age(GdkEvent* event);

#endif
