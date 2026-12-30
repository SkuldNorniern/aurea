#include "window.h"
#include "utils.h"
#include "monitor.h"
#include "menu.h"
#include "common/menu_table.h"
#include "ime.h"
#include "keyboard.h"
#include "window_state.h"
#include "chrome.h"
#include "pen.h"
#include "touch.h"
#include "raw.h"
#include "drop.h"
#include "gesture.h"
#include "text.h"
#include "control.h"
#include "elements.h"
#include "common/shortcuts.h"
#include "common/errors.h"
#include "common/input.h"
#include "common/rust_callbacks.h"
#include "common/types.h"
#include <gtk/gtk.h>
#include <gdk/gdkkeysyms.h>
#include <limits.h>
#include <string.h>
#ifdef GDK_WINDOWING_X11
#include <gdk/gdkx.h>
#endif
#if defined(GDK_WINDOWING_X11) && defined(AUREA_HAVE_X11_XCB)
#include <X11/Xlib-xcb.h>
#endif
#ifdef GDK_WINDOWING_WAYLAND
#include <gdk/gdkwayland.h>
#endif


#define AUREA_WINDOW_KEY "aurea-window"

static void window_free(gpointer data) {
    NgLinuxWindow* w = data;
    g_clear_object(&w->zoom);
    g_clear_object(&w->rotate);
    g_clear_object(&w->cursor);
    g_free(w);
}

NgLinuxWindow* ng_linux_window_state(GtkWidget* window) {
    NgLinuxWindow* w = g_object_get_data(G_OBJECT(window), AUREA_WINDOW_KEY);
    if (!w) {
        w = g_new0(NgLinuxWindow, 1);
        g_object_set_data_full(G_OBJECT(window), AUREA_WINDOW_KEY, w, window_free);
    }
    return w;
}

NgLinuxWindow* ng_linux_window_find(GtkWidget* window) {
    return g_object_get_data(G_OBJECT(window), AUREA_WINDOW_KEY);
}

static GtkWidget* main_vbox_of(GtkWidget* window) {
    return GTK_IS_WINDOW(window) ? ng_linux_window_state(window)->main_vbox : NULL;
}

/* Tells Rust about `widget`'s lifecycle `code`, if it listens for them. */
static void ng_linux_lifecycle(GtkWidget* widget, unsigned int code) {
    if (ng_linux_window_state(widget)->lifecycle) ng_invoke_lifecycle_callback((void*)widget, code);
}

static gboolean on_key_press(GtkWidget* widget, GdkEventKey* event, gpointer data);
static gboolean on_key_release(GtkWidget* widget, GdkEventKey* event, gpointer data);
static gboolean on_button_press(GtkWidget* widget, GdkEventButton* event, gpointer data);
static gboolean on_button_release(GtkWidget* widget, GdkEventButton* event, gpointer data);
static gboolean on_motion_notify(GtkWidget* widget, GdkEventMotion* event, gpointer data);
static gboolean on_scroll(GtkWidget* widget, GdkEventScroll* event, gpointer data);
static gboolean on_configure_event(GtkWidget* widget, GdkEventConfigure* event, gpointer data);
static gboolean on_focus_in(GtkWidget* widget, GdkEventFocus* event, gpointer data);
static gboolean on_focus_out(GtkWidget* widget, GdkEventFocus* event, gpointer data);
static gboolean on_enter(GtkWidget* widget, GdkEventCrossing* event, gpointer data);
static gboolean on_leave(GtkWidget* widget, GdkEventCrossing* event, gpointer data);

static gboolean on_delete_event(GtkWidget* widget, GdkEvent* event, gpointer data) {
    (void)event;
    (void)data;
    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (!w->close_guard && !w->hide_on_close) return FALSE;
    ng_linux_lifecycle(widget, 5);
    if (w->close_guard) return TRUE;
    if (w->hide_on_close) {
        gtk_widget_hide(widget);
        return TRUE;
    }
    return FALSE;
}

static void on_window_destroy(GtkWidget* widget, gpointer data) {
    (void)data;
    ng_linux_lifecycle(widget, 5);
    ng_invoke_window_closed(widget);
    ng_linux_menu_window_destroyed(widget);
    /* the box goes with the window; the window stays until Rust drops it */
    NgLinuxWindow* state = ng_linux_window_find(widget);
    if (state) state->main_vbox = NULL;
    if (gtk_main_level() == 0) return;

    GList* toplevels = gtk_window_list_toplevels();
    int remaining = 0;
    for (GList* item = toplevels; item != NULL; item = item->next) {
        GtkWidget* other = GTK_WIDGET(item->data);
        if (other != widget && gtk_widget_get_visible(other)) remaining++;
    }
    g_list_free(toplevels);

    if (remaining == 0) gtk_main_quit();
}

#define NG_LINUX_UNSIZED_STATES \
    (GDK_WINDOW_STATE_MAXIMIZED | GDK_WINDOW_STATE_FULLSCREEN | GDK_WINDOW_STATE_TILED | \
     GDK_WINDOW_STATE_ICONIFIED)

static void place_window(GtkWidget* widget, const int* rect, int maximized);

static void end_placement(NgLinuxWindow* w) {
    w->placement_pending = FALSE;
    w->pending_maximize = FALSE;
}

/* Makes the placement held back while fullscreen, if there is one. */
static void place_later(GtkWidget* widget, NgLinuxWindow* w) {
    if (!w->later) return;
    w->later = FALSE;
    place_window(widget, w->later_rect, w->later_maximize);
}

static gboolean on_window_state_event(GtkWidget* widget, GdkEventWindowState* event, gpointer data) {
    (void)data;
    NgLinuxWindow* w = ng_linux_window_state(widget);
    GdkWindowState now = event->new_window_state;
    /* a maximize asked for is answered by the state, not by the configures or the unmaximize before */
    if ((event->changed_mask & NG_LINUX_UNSIZED_STATES) &&
        (!w->pending_maximize || (now & GDK_WINDOW_STATE_MAXIMIZED))) {
        end_placement(w);
    }
    if (event->changed_mask & GDK_WINDOW_STATE_FULLSCREEN) {
        gboolean entered = (now & GDK_WINDOW_STATE_FULLSCREEN) != 0;
        if (entered && !w->fullscreen_retry) {
            GdkWindowState before = now ^ event->changed_mask;
            w->maximized_below_fullscreen = (before & GDK_WINDOW_STATE_MAXIMIZED) != 0;
        }
        if (!w->fullscreen_retry) {
            ng_linux_lifecycle(widget, 16);
        } else if (entered) {
            w->fullscreen_retry = FALSE;
        }
        if (!entered && !w->fullscreen_retry) place_later(widget, w);
    }
    if (!(event->changed_mask & GDK_WINDOW_STATE_ICONIFIED)) return FALSE;
    if (event->new_window_state & GDK_WINDOW_STATE_ICONIFIED) {
        ng_linux_lifecycle(widget, 6);
        ng_linux_lifecycle(widget, 9);
    } else {
        ng_linux_lifecycle(widget, 7);
        ng_linux_lifecycle(widget, 10);
    }
    return FALSE;
}


static void on_realize_uncompressed(GtkWidget* widget, gpointer data) {
    (void)data;
    GdkWindow* window = gtk_widget_get_window(widget);
    if (window) gdk_window_set_event_compression(window, FALSE);
}

/* A window asked bigger than the monitor's work area would hide its own edges. */
static void ng_linux_fit_work_area(int* width, int* height) {
    GdkDisplay* display = gdk_display_get_default();
    if (!display) return;
    GdkMonitor* monitor = gdk_display_get_primary_monitor(display);
    if (!monitor && gdk_display_get_n_monitors(display) > 0) monitor = gdk_display_get_monitor(display, 0);
    if (!monitor) return;
    GdkRectangle work;
    gdk_monitor_get_workarea(monitor, &work);
    if (work.width > 0 && *width > work.width) *width = work.width;
    if (work.height > 0 && *height > work.height) *height = work.height;
}

double ng_linux_event_age(GdkEvent* event) {
    guint32 stamp = gdk_event_get_time(event);
    if (stamp == GDK_CURRENT_TIME) return 0.0;
    guint32 now = (guint32)(g_get_monotonic_time() / 1000);
    return (double)(guint32)(now - stamp) / 1000.0;
}

unsigned int ng_linux_modifiers(GdkModifierType state) {
    unsigned int mods = 0;
    if (state & GDK_SHIFT_MASK) mods |= NG_MOD_SHIFT;
    if (state & GDK_CONTROL_MASK) mods |= NG_MOD_CTRL;
    if (state & GDK_MOD1_MASK) mods |= NG_MOD_ALT;
    if (state & GDK_SUPER_MASK || state & GDK_META_MASK) mods |= NG_MOD_META;
    return mods;
}

static unsigned int ng_linux_keycode_from_keyval(guint keyval) {
    gunichar ch = gdk_keyval_to_unicode(gdk_keyval_to_upper(keyval));
    if (ch >= 'A' && ch <= 'Z') {
        return NG_KEY_A + (unsigned int)(ch - 'A');
    }
    if (ch >= '0' && ch <= '9') {
        return NG_KEY_0 + (unsigned int)(ch - '0');
    }

    switch (ch) {
        case '-': case '_': return NG_KEY_MINUS;
        case '=': case '+': return NG_KEY_EQUALS;
        case '[': case '{': return NG_KEY_LEFT_BRACKET;
        case ']': case '}': return NG_KEY_RIGHT_BRACKET;
        case '\\': case '|': return NG_KEY_BACKSLASH;
        case ';': case ':': return NG_KEY_SEMICOLON;
        case '\'': case '"': return NG_KEY_APOSTROPHE;
        case '`': case '~': return NG_KEY_GRAVE;
        case ',': case '<': return NG_KEY_COMMA;
        case '.': case '>': return NG_KEY_PERIOD;
        case '/': case '?': return NG_KEY_SLASH;
        default: break;
    }

    switch (keyval) {
        case GDK_KEY_space:
            return NG_KEY_SPACE;
        case GDK_KEY_Return:
        case GDK_KEY_KP_Enter:
            return NG_KEY_ENTER;
        case GDK_KEY_Escape:
            return NG_KEY_ESCAPE;
        case GDK_KEY_Tab:
        /* Shift+Tab on the usual layouts; Shift still comes in the modifiers */
        case GDK_KEY_ISO_Left_Tab:
            return NG_KEY_TAB;
        case GDK_KEY_BackSpace:
            return NG_KEY_BACKSPACE;
        case GDK_KEY_Delete:
            return NG_KEY_DELETE;
        case GDK_KEY_Insert:
            return NG_KEY_INSERT;
        case GDK_KEY_Home:
            return NG_KEY_HOME;
        case GDK_KEY_End:
            return NG_KEY_END;
        case GDK_KEY_Page_Up:
            return NG_KEY_PAGE_UP;
        case GDK_KEY_Page_Down:
            return NG_KEY_PAGE_DOWN;
        case GDK_KEY_Up:
            return NG_KEY_UP;
        case GDK_KEY_Down:
            return NG_KEY_DOWN;
        case GDK_KEY_Left:
            return NG_KEY_LEFT;
        case GDK_KEY_Right:
            return NG_KEY_RIGHT;
        case GDK_KEY_F1:
            return NG_KEY_F1;
        case GDK_KEY_F2:
            return NG_KEY_F2;
        case GDK_KEY_F3:
            return NG_KEY_F3;
        case GDK_KEY_F4:
            return NG_KEY_F4;
        case GDK_KEY_F5:
            return NG_KEY_F5;
        case GDK_KEY_F6:
            return NG_KEY_F6;
        case GDK_KEY_F7:
            return NG_KEY_F7;
        case GDK_KEY_F8:
            return NG_KEY_F8;
        case GDK_KEY_F9:
            return NG_KEY_F9;
        case GDK_KEY_F10:
            return NG_KEY_F10;
        case GDK_KEY_F11:
            return NG_KEY_F11;
        case GDK_KEY_F12:
            return NG_KEY_F12;
        case GDK_KEY_Caps_Lock:
            return NG_KEY_CAPS_LOCK;
        case GDK_KEY_Shift_L:
        case GDK_KEY_Shift_R:
            return NG_KEY_SHIFT;
        case GDK_KEY_Control_L:
        case GDK_KEY_Control_R:
            return NG_KEY_CONTROL;
        case GDK_KEY_Alt_L:
        case GDK_KEY_Alt_R:
            return NG_KEY_ALT;
        case GDK_KEY_Super_L:
        case GDK_KEY_Super_R:
        case GDK_KEY_Meta_L:
        case GDK_KEY_Meta_R:
            return NG_KEY_META;
        default:
            return NG_KEY_UNKNOWN;
    }
}

static int ng_linux_mouse_button_from_event(guint button) {
    switch (button) {
        case 1:
            return 0;
        case 3:
            return 1;
        case 2:
            return 2;
        default:
            return button >= 8 ? (int)button - 5 : (int)button;
    }
}


static gboolean on_key_press(GtkWidget* widget, GdkEventKey* event, gpointer data) {
    (void)data;
    ng_linux_keyboard_key(event);
    unsigned int mods = ng_linux_modifiers(event->state);
    unsigned int keycode = ng_linux_keycode_from_keyval(event->keyval);

    if (!ng_linux_ime_composing(widget)) {
        if (ng_linux_menu_key_press(widget, event, keycode, mods)) return TRUE;
        ng_invoke_key_event((void*)widget, keycode, 1, mods);
        if (ng_shortcuts_match((void*)widget, keycode, mods)) return TRUE;
    }

    if (ng_linux_ime_filter(widget, event)) return TRUE;
    ng_linux_text_key(widget, event);
    return FALSE;
}

static gboolean on_key_release(GtkWidget* widget, GdkEventKey* event, gpointer data) {
    (void)data;
    ng_linux_keyboard_key(event);
    if (ng_linux_menu_key_release(widget, event)) return TRUE;
    unsigned int mods = ng_linux_modifiers(event->state);
    unsigned int keycode = ng_linux_keycode_from_keyval(event->keyval);
    int composing = ng_linux_ime_composing(widget);
    if (ng_linux_ime_filter(widget, event)) return TRUE;
    if (!composing) ng_invoke_key_event((void*)widget, keycode, 0, mods);
    return FALSE;
}

/* Whether this event is one the window already handled. Identical type, time, button and root
   position means the same event delivered twice. */
static gboolean seen_before(GtkWidget* widget, GdkEvent* event) {
    NgLinuxWindow* w = ng_linux_window_state(widget);
    double x = 0.0;
    double y = 0.0;
    gdk_event_get_root_coords(event, &x, &y);
    guint button = 0;
    if (event->type == GDK_BUTTON_PRESS || event->type == GDK_BUTTON_RELEASE) button = event->button.button;
    NgLinuxLastEvent now = {TRUE, event->type, gdk_event_get_time(event), button, x, y};
    NgLinuxLastEvent* last = &w->last;
    gboolean same = last->valid && last->type == now.type && last->time == now.time &&
        last->button == now.button && last->x == now.x && last->y == now.y;
    *last = now;
    return same;
}

static NgLinuxPointer* ng_linux_pointer(GtkWidget* window) {
    return &ng_linux_window_state(window)->pointer;
}

static GtkWidget* ng_linux_window_content(GtkWidget* window) {
    GtkWidget* vbox = main_vbox_of(window);
    if (!vbox) return NULL;
    GtkWidget* content = vbox;
    GList* children = gtk_container_get_children(GTK_CONTAINER(vbox));
    for (GList* item = children; item != NULL; item = item->next) {
        if (!GTK_IS_MENU_BAR(item->data)) {
            content = GTK_WIDGET(item->data);
            break;
        }
    }
    g_list_free(children);
    return content;
}

void ng_linux_content_origin(GtkWidget* window, int* x, int* y) {
    GtkWidget* content = ng_linux_window_content(window);
    *x = 0;
    *y = 0;
    if (content && !gtk_widget_translate_coordinates(content, window, 0, 0, x, y)) {
        *x = 0;
        *y = 0;
    }
}

static void ng_linux_content_point(GtkWidget* window, GdkWindow* from, double* x, double* y) {
    GdkWindow* top = gtk_widget_get_window(window);
    while (from && from != top) {
        gdk_window_coords_to_parent(from, *x, *y, x, y);
        from = gdk_window_get_parent(from);
    }
    int ox = 0;
    int oy = 0;
    ng_linux_content_origin(window, &ox, &oy);
    *x -= ox;
    *y -= oy;
}

/* Wayland tells only of the window that holds the pointer. */
NGHandle ng_linux_window_under_pointer(double* x, double* y) {
    GdkDisplay* display = gdk_display_get_default();
    GdkSeat* seat = display ? gdk_display_get_default_seat(display) : NULL;
    GdkDevice* pointer = seat ? gdk_seat_get_pointer(seat) : NULL;
    if (!x || !y || !pointer) return NULL;
    GdkWindow* under = gdk_device_get_window_at_position_double(pointer, x, y);
    gpointer widget = NULL;
    if (under) gdk_window_get_user_data(gdk_window_get_toplevel(under), &widget);
    if (!widget || !GTK_IS_WINDOW(widget) || !ng_linux_window_find(widget)) return NULL;
    ng_linux_content_point(widget, under, x, y);
    return (NGHandle)widget;
}

static int ng_linux_click_count(GtkWidget* widget, GdkEventButton* event) {
    NgLinuxPointer* p = ng_linux_pointer(widget);

    gint time = 400;
    gint distance = 5;
    g_object_get(gtk_widget_get_settings(widget),
        "gtk-double-click-time", &time,
        "gtk-double-click-distance", &distance,
        NULL);
    double dx = event->x_root - p->last_x;
    double dy = event->y_root - p->last_y;
    gboolean again = p->count > 0 && event->button == p->last_button &&
        event->time - p->last_time <= (guint32)time &&
        dx * dx + dy * dy <= (double)(distance * distance);

    p->count = again ? p->count + 1 : 1;
    p->last_button = event->button;
    p->last_time = event->time;
    p->last_x = event->x_root;
    p->last_y = event->y_root;
    return p->count;
}


/* NG_POINTER_PEN or NG_POINTER_TOUCH when the device behind `event` is one, else 0. */
static unsigned int ng_linux_pointer_bits(GdkEvent* event) {
    GdkDevice* device = gdk_event_get_source_device(event);
    if (!device) return 0;
    GdkInputSource source = gdk_device_get_source(device);
    return ng_linux_pen_bits(source) | ng_linux_touch_bits(source);
}

static gboolean on_button_press(GtkWidget* widget, GdkEventButton* event, gpointer data) {
    (void)data;
    if (event->type != GDK_BUTTON_PRESS) return FALSE;
    if (seen_before(widget, (GdkEvent*)event)) return FALSE;
    if (ng_linux_chrome_press(widget, event)) return TRUE;
    unsigned int mods = ng_linux_modifiers(event->state) | ng_linux_pointer_bits((GdkEvent*)event);
    int button = ng_linux_mouse_button_from_event(event->button);
    int click_count = ng_linux_click_count(widget, event);
    double x = event->x;
    double y = event->y;
    ng_linux_content_point(widget, event->window, &x, &y);
    if (button < 8) ng_linux_pointer(widget)->held |= 1u << button;
    ng_linux_ime_reset(widget);
    ng_invoke_mouse_button((void*)widget, button, 1, mods, x, y, click_count);
    if (event->button == 1) ng_linux_pen_report(widget, (GdkEvent*)event, x, y, event->state, PEN_DOWN);
    return FALSE;
}

static gboolean on_button_release(GtkWidget* widget, GdkEventButton* event, gpointer data) {
    (void)data;
    if (seen_before(widget, (GdkEvent*)event)) return FALSE;
    unsigned int mods = ng_linux_modifiers(event->state) | ng_linux_pointer_bits((GdkEvent*)event);
    int button = ng_linux_mouse_button_from_event(event->button);
    double x = event->x;
    double y = event->y;
    ng_linux_content_point(widget, event->window, &x, &y);
    if (button < 8) ng_linux_pointer(widget)->held &= ~(1u << button);
    ng_invoke_mouse_button((void*)widget, button, 0, mods, x, y, 1);
    if (event->button == 1) ng_linux_pen_report(widget, (GdkEvent*)event, x, y, event->state, PEN_UP);
    return FALSE;
}

static gboolean on_motion_notify(GtkWidget* widget, GdkEventMotion* event, gpointer data) {
    (void)data;
    if (seen_before(widget, (GdkEvent*)event)) return FALSE;
    if (ng_linux_chrome_motion(widget, event)) return FALSE;
    double x = event->x;
    double y = event->y;
    ng_linux_content_point(widget, event->window, &x, &y);
    unsigned int buttons = 0;
    if (event->state & GDK_BUTTON1_MASK) buttons |= 1u << 0;
    if (event->state & GDK_BUTTON3_MASK) buttons |= 1u << 1;
    if (event->state & GDK_BUTTON2_MASK) buttons |= 1u << 2;
    buttons |= ng_linux_pointer(widget)->held & ~7u;
    ng_invoke_mouse_move((void*)widget, x, y, buttons,
                         ng_linux_modifiers(event->state) | ng_linux_pointer_bits((GdkEvent*)event));
    ng_linux_pen_report(widget, (GdkEvent*)event, x, y, event->state,
               (event->state & GDK_BUTTON1_MASK) ? PEN_MOVE : PEN_HOVER);

    ng_linux_raw_motion(widget, event);
    return FALSE;
}

static gboolean on_scroll(GtkWidget* widget, GdkEventScroll* event, gpointer data) {
    (void)data;
    unsigned int mods = ng_linux_modifiers(event->state);
    double dx = 0.0;
    double dy = 0.0;

    if (!gdk_event_get_scroll_deltas((GdkEvent*)event, &dx, &dy)) {
        switch (event->direction) {
            case GDK_SCROLL_UP:
                dy = -1.0;
                break;
            case GDK_SCROLL_DOWN:
                dy = 1.0;
                break;
            case GDK_SCROLL_LEFT:
                dx = -1.0;
                break;
            case GDK_SCROLL_RIGHT:
                dx = 1.0;
                break;
            default:
                break;
        }
    }

    /* a smooth stop event, or one without deltas, scrolls nothing */
    if (dx == 0.0 && dy == 0.0) return FALSE;
    /* gdk is down positive; smooth deltas count in clicks too. rust turns them into pixels */
    ng_invoke_scroll((void*)widget, 0.0, 0.0, 1, dx, -dy, NG_SCROLL_WHEEL, NG_SCROLL_DISCRETE, 0,
                     mods);
    return FALSE;
}


static gboolean on_focus_in(GtkWidget* widget, GdkEventFocus* event, gpointer data) {
    (void)event; (void)data;
    ng_linux_ime_focus(widget, 1);
    gtk_window_set_urgency_hint(GTK_WINDOW(widget), FALSE);
    ng_invoke_focus_changed((void*)widget, 1);
    ng_invoke_keyboard_changed();
    return FALSE;
}

static gboolean on_focus_out(GtkWidget* widget, GdkEventFocus* event, gpointer data) {
    (void)event; (void)data;
    ng_linux_ime_focus(widget, 0);
    ng_invoke_focus_changed((void*)widget, 0);
    return FALSE;
}

static gboolean ng_linux_crossing_is_inside(GtkWidget* widget, GdkEventCrossing* event) {
    return ng_linux_pointer(widget)->held != 0 ||
        event->detail == GDK_NOTIFY_INFERIOR ||
        event->window != gtk_widget_get_window(widget);
}

static gboolean on_enter(GtkWidget* widget, GdkEventCrossing* event, gpointer data) {
    (void)data;
    if (ng_linux_crossing_is_inside(widget, event)) return FALSE;
    ng_invoke_cursor_entered((void*)widget, 1);
    return FALSE;
}

static gboolean on_leave(GtkWidget* widget, GdkEventCrossing* event, gpointer data) {
    (void)data;
    if (ng_linux_crossing_is_inside(widget, event)) return FALSE;
    ng_invoke_cursor_entered((void*)widget, 0);
    return FALSE;
}

/* How long a placement made after show waits for the compositor to answer. */
#define NG_LINUX_PLACEMENT_WAIT_US (200 * 1000)

/* How often a placement is looked at after the compositor may have undone it: for a second, or
   longer when the app is too busy to look. */
#define NG_LINUX_REASSERTS 40
#define NG_LINUX_REASSERT_TICK_MS 25

/* Whether a configure of `width` x `height` ends a pending placement. Before show, any configure
   does. After show: the size asked for; any size other than the one before the ask, which the
   compositor chose; or the wait running out. The size before the ask is what an older configure
   still shows, so it cannot end the placement. */
static gboolean placement_answered(NgLinuxWindow* w, int width, int height) {
    /* a maximize shows in the state event; only the wait running out ends it otherwise */
    if (w->pending_maximize) return g_get_monotonic_time() >= w->pending_deadline;
    if (w->pending_width < 0) return TRUE;
    if (width == w->pending_width && height == w->pending_height) return TRUE;
    if (width != w->pending_from_width || height != w->pending_from_height) return TRUE;
    return g_get_monotonic_time() >= w->pending_deadline;
}

/* Keeps the window's place and size as the restored rect, unless it is maximized, tiled,
   fullscreen or iconified now. */
static void record_restored(GtkWidget* widget, NgLinuxWindow* w) {
    GdkWindow* gdk = gtk_widget_get_window(widget);
    if (gdk && (gdk_window_get_state(gdk) & NG_LINUX_UNSIZED_STATES)) return;
    gtk_window_get_position(GTK_WINDOW(widget), &w->restored[0], &w->restored[1]);
    gtk_window_get_size(GTK_WINDOW(widget), &w->restored[2], &w->restored[3]);
    w->has_restored = TRUE;
}

/* One configure handler: the scale, the restored rect and the lifecycle moves. */
static gboolean on_configure_event(GtkWidget* widget, GdkEventConfigure* event, gpointer data) {
    (void)data;
    NgLinuxWindow* w = ng_linux_window_state(widget);
    w->configured = TRUE;
    GdkWindow* gdk = gtk_widget_get_window(widget);
    if (gdk && w->on_scale) w->on_scale((void*)widget, (float)gdk_window_get_scale_factor(gdk));
    if (w->placement_pending && placement_answered(w, event->width, event->height)) end_placement(w);
    if (!w->placement_pending) record_restored(widget, w);
    if (!w->lifecycle) return FALSE;
    if (w->x != event->x || w->y != event->y) {
        w->x = event->x;
        w->y = event->y;
        ng_invoke_lifecycle_callback((void*)widget, 11);
    }
    if (w->width != event->width || w->height != event->height) {
        w->width = event->width;
        w->height = event->height;
        ng_invoke_lifecycle_callback((void*)widget, 12);
    }
    return FALSE;
}

/* A window with everything wired, not yet shown. */
static GtkWidget* new_window(const char* title, int width, int height) {
    GtkWidget* window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    /* the Rust Window owns this ref: GTK destroys a window on close or with its parent, and the
       handle must stay valid until ng_linux_destroy_window lets go */
    g_object_ref(window);
    gtk_window_set_title(GTK_WINDOW(window), title);
    ng_linux_fit_work_area(&width, &height);
    gtk_window_set_default_size(GTK_WINDOW(window), width, height);

    gtk_widget_add_events(
        window,
        GDK_KEY_PRESS_MASK | GDK_KEY_RELEASE_MASK | GDK_BUTTON_PRESS_MASK |
            GDK_BUTTON_RELEASE_MASK | GDK_POINTER_MOTION_MASK | GDK_SCROLL_MASK |
            GDK_ENTER_NOTIFY_MASK | GDK_LEAVE_NOTIFY_MASK | GDK_FOCUS_CHANGE_MASK);

    ng_linux_window_state(window);
    ng_linux_watch_monitors();
    ng_linux_ime_attach(window);
    g_signal_connect(window, "realize", G_CALLBACK(on_realize_uncompressed), NULL);
    g_signal_connect(window, "key-press-event", G_CALLBACK(on_key_press), NULL);
    g_signal_connect(window, "key-release-event", G_CALLBACK(on_key_release), NULL);
    g_signal_connect(window, "button-press-event", G_CALLBACK(on_button_press), NULL);
    g_signal_connect(window, "button-release-event", G_CALLBACK(on_button_release), NULL);
    g_signal_connect(window, "motion-notify-event", G_CALLBACK(on_motion_notify), NULL);
    g_signal_connect(window, "scroll-event", G_CALLBACK(on_scroll), NULL);
    g_signal_connect(window, "focus-in-event", G_CALLBACK(on_focus_in), NULL);
    g_signal_connect(window, "focus-out-event", G_CALLBACK(on_focus_out), NULL);
    g_signal_connect(window, "enter-notify-event", G_CALLBACK(on_enter), NULL);
    g_signal_connect(window, "leave-notify-event", G_CALLBACK(on_leave), NULL);
    ng_linux_accept_drops(window);

    g_signal_connect(window, "destroy", G_CALLBACK(on_window_destroy), NULL);
    g_signal_connect(window, "delete-event", G_CALLBACK(on_delete_event), NULL);
    g_signal_connect(window, "window-state-event", G_CALLBACK(on_window_state_event), NULL);
    g_signal_connect(window, "configure-event", G_CALLBACK(on_configure_event), NULL);
    ng_linux_connect_gestures(window);

    GtkWidget* main_vbox = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    gtk_container_add(GTK_CONTAINER(window), main_vbox);
    ng_linux_window_state(window)->main_vbox = main_vbox;
    return window;
}

NGHandle ng_linux_create_window(const char* title, int width, int height) {
    if (!title) return NULL;

    GtkWidget* window = new_window(title, width, height);
    gtk_widget_show_all(window);
    return (NGHandle)window;
}

NGHandle ng_linux_create_window_with_type(const char* title, int width, int height, int window_type) {
    NGHandle handle = ng_linux_create_window(title, width, height);
    if (!handle) return NULL;

    GdkWindowTypeHint hint = GDK_WINDOW_TYPE_HINT_NORMAL;
    switch (window_type) {
        case 1:
            hint = GDK_WINDOW_TYPE_HINT_POPUP_MENU;
            break;
        case 2:
            hint = GDK_WINDOW_TYPE_HINT_TOOLBAR;
            break;
        case 3:
            hint = GDK_WINDOW_TYPE_HINT_UTILITY;
            break;
        case 4:
        case 5:
            hint = GDK_WINDOW_TYPE_HINT_DIALOG;
            break;
        default:
            break;
    }
    gtk_window_set_type_hint(GTK_WINDOW(handle), hint);
    if (window_type == 4) gtk_window_set_skip_taskbar_hint(GTK_WINDOW(handle), TRUE);
    return handle;
}

/* After a sheet hides, its owner comes back to the front. */
static void on_sheet_hide(GtkWidget* sheet, gpointer data) {
    (void)data;
    GtkWindow* owner = gtk_window_get_transient_for(GTK_WINDOW(sheet));
    /* the sheet also hides while its owner is torn down; don't raise a dying window */
    if (owner && gtk_widget_get_visible(GTK_WIDGET(owner)) &&
        !gtk_widget_in_destruction(GTK_WIDGET(owner))) {
        gtk_window_present(owner);
    }
}

/* A modal dialog over `parent`, in a group with it, so only that parent is blocked. */
/* Centres the sheet's frame on its owner's. GTK centres the client areas, and a window manager
   that takes the asked position for the frame's corner (muffin) then puts the sheet a title bar
   too low. */
static void centre_sheet(GtkWidget* sheet) {
    GtkWindow* owner = gtk_window_get_transient_for(GTK_WINDOW(sheet));
    GdkWindow* outer = owner ? gtk_widget_get_window(GTK_WIDGET(owner)) : NULL;
    GdkWindow* inner = gtk_widget_get_window(sheet);
    if (!outer || !inner || !gtk_widget_get_mapped(sheet)) return;
    GdkRectangle of, sf;
    gdk_window_get_frame_extents(outer, &of);
    gdk_window_get_frame_extents(inner, &sf);
    int x = of.x + (of.width - sf.width) / 2;
    int y = of.y + (of.height - sf.height) / 2;
    if (x != sf.x || y != sf.y) gtk_window_move(GTK_WINDOW(sheet), x, y);
}

static gboolean on_sheet_map(GtkWidget* sheet, GdkEvent* event, gpointer data) {
    (void)event;
    (void)data;
    centre_sheet(sheet);
    return FALSE;
}

/* A sheet opened before its owner was placed follows the placement, once. */
static gboolean on_owner_placed(GtkWidget* owner, GdkEvent* event, gpointer sheet) {
    (void)event;
    g_signal_handlers_disconnect_by_func(owner, G_CALLBACK(on_owner_placed), sheet);
    centre_sheet(GTK_WIDGET(sheet));
    return FALSE;
}

NGHandle ng_linux_create_sheet(NGHandle parent, const char* title, int width, int height) {
    if (!title || !GTK_IS_WINDOW(parent)) return NULL;

    GtkWidget* sheet = new_window(title, width, height);
    GtkWindow* owner = GTK_WINDOW(parent);
    GtkWindow* window = GTK_WINDOW(sheet);
    gtk_window_set_type_hint(window, GDK_WINDOW_TYPE_HINT_DIALOG);
    gtk_window_set_transient_for(window, owner);
    gtk_window_set_destroy_with_parent(window, TRUE);
    gtk_window_set_skip_taskbar_hint(window, TRUE);
    gtk_window_set_position(window, GTK_WIN_POS_CENTER_ON_PARENT);
    gtk_window_set_modal(window, TRUE);

    /* The default group holds every window that has none, so a parent without one gets its own. */
    GtkWindowGroup* group = gtk_window_get_group(owner);
    if (group == gtk_window_get_group(NULL)) {
        group = gtk_window_group_new();
        gtk_window_group_add_window(group, owner);
        g_object_unref(group);
        group = gtk_window_get_group(owner);
    }
    gtk_window_group_add_window(group, window);

    g_signal_connect(sheet, "hide", G_CALLBACK(on_sheet_hide), NULL);
    g_signal_connect_after(sheet, "map-event", G_CALLBACK(on_sheet_map), NULL);
    if (!ng_linux_window_state(GTK_WIDGET(owner))->configured) {
        g_signal_connect_object(owner, "configure-event", G_CALLBACK(on_owner_placed), sheet, G_CONNECT_AFTER);
    }
    gtk_widget_show_all(sheet);
    return (NGHandle)sheet;
}

float ng_linux_get_scale_factor(NGHandle window) {
    if (!GTK_IS_WIDGET(window)) return 1.0f;
    GdkWindow* gdk = gtk_widget_get_window((GtkWidget*)window);
    return gdk ? (float)gdk_window_get_scale_factor(gdk) : 1.0f;
}

void ng_linux_window_set_scale_factor_callback(NGHandle window, ScaleFactorCallback callback) {
    if (!GTK_IS_WINDOW(window)) return;
    ng_linux_window_state((GtkWidget*)window)->on_scale = callback;
}

void ng_linux_destroy_window(NGHandle handle) {
    if (!GTK_IS_WINDOW(handle)) return;
    GtkWidget* window = (GtkWidget*)handle;
    gtk_widget_destroy(window);
    g_object_unref(window);
}

/* The caller owns an element with no parent: still floating, or the ref detach kept. Destroy alone
   leaves that ref, so drop it too. A parented one goes with its parent's ref. */
void ng_linux_destroy_element(NGHandle element) {
    if (!GTK_IS_WIDGET(element)) return;
    GtkWidget* widget = (GtkWidget*)element;
    gboolean ours = !gtk_widget_get_parent(widget) && !GTK_IS_WINDOW(widget);
    if (ours && g_object_is_floating(widget)) g_object_ref_sink(widget);
    gtk_widget_destroy(widget);
    if (ours) g_object_unref(widget);
}

void ng_linux_element_retain(NGHandle element) {
    if (GTK_IS_WIDGET(element)) g_object_ref(element);
}

void ng_linux_element_release(NGHandle element) {
    if (GTK_IS_WIDGET(element)) g_object_unref(element);
}

/* Takes the element out of its parent and keeps one reference for the caller. */
int ng_linux_detach_element(NGHandle element) {
    if (!GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    GtkWidget* widget = (GtkWidget*)element;
    GtkWidget* parent = gtk_widget_get_parent(widget);
    if (!parent) return NG_SUCCESS;
    if (!GTK_IS_CONTAINER(parent)) return NG_ERROR_PLATFORM_SPECIFIC;
    g_object_ref(widget);
    ng_linux_unparent(widget);
    return NG_SUCCESS;
}

void ng_linux_window_focus(NGHandle window) {
    if (GTK_IS_WINDOW(window)) gtk_window_present(GTK_WINDOW(window));
}

void ng_linux_window_show(NGHandle window) {
    if (GTK_IS_WIDGET(window)) gtk_widget_show(GTK_WIDGET(window));
}

void ng_linux_window_hide(NGHandle window) {
    if (GTK_IS_WIDGET(window)) gtk_widget_hide(GTK_WIDGET(window));
}

void ng_linux_window_set_close_guard(NGHandle window, int guarded) {
    if (!GTK_IS_WINDOW(window)) return;
    ng_linux_window_state((GtkWidget*)window)->close_guard = guarded ? TRUE : FALSE;
}

int ng_linux_window_set_hide_on_close(NGHandle window, int hide) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    ng_linux_window_state((GtkWidget*)window)->hide_on_close = hide ? TRUE : FALSE;
    return NG_SUCCESS;
}

int ng_linux_window_is_visible(NGHandle window) {
    if (!GTK_IS_WIDGET(window)) return 0;
    return gtk_widget_get_visible((GtkWidget*)window) ? 1 : 0;
}

/* GTK says only whether the window is shown and not minimized; other windows over it are not
 * known, so a shown window reads as visible. */
int ng_linux_window_occlusion(NGHandle window) {
    if (!GTK_IS_WIDGET(window) || !gtk_widget_get_visible((GtkWidget*)window)) return 2;
    GdkWindow* gdk = gtk_widget_get_window((GtkWidget*)window);
    if (gdk && (gdk_window_get_state(gdk) & GDK_WINDOW_STATE_ICONIFIED)) return 2;
    return 0;
}

int ng_linux_set_window_content(NGHandle window_handle, NGHandle content_handle) {
    if (!GTK_IS_WINDOW(window_handle) || !GTK_IS_WIDGET(content_handle)) return NG_ERROR_INVALID_HANDLE;

    GtkWidget* window = (GtkWidget*)window_handle;
    GtkWidget* content = (GtkWidget*)content_handle;
    GtkWidget* vbox = main_vbox_of(window);
    if (!vbox) return NG_ERROR_PLATFORM_SPECIFIC;

    /* The content may be one of the children removed here, so keep it alive across the removal. */
    g_object_ref(content);
    GList* children = gtk_container_get_children(GTK_CONTAINER(vbox));
    for (GList* item = children; item != NULL; item = item->next) {
        GtkWidget* old = GTK_WIDGET(item->data);
        if (GTK_IS_MENU_BAR(old)) continue;
        /* The old content stays alive for its owner, which detaches and destroys it. */
        if (old != content) g_object_ref(old);
        gtk_container_remove(GTK_CONTAINER(vbox), old);
    }
    g_list_free(children);

    ng_linux_unparent(content);
    gtk_box_pack_end(GTK_BOX(vbox), content, TRUE, TRUE, 0);
    /* a placement not yet answered wins over the first size of canvases put in after it too */
    NgLinuxWindow* state = ng_linux_window_state(window);
    if (state && state->placement_pending) {
        ng_linux_canvases_drop_first_size(content);
    }
    g_object_unref(content);
    gtk_widget_show_all(window);
    return NG_SUCCESS;
}

void ng_linux_window_set_lifecycle_callback(NGHandle window) {
    if (!GTK_IS_WINDOW(window)) return;
    GtkWidget* widget = (GtkWidget*)window;
    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (w->lifecycle) return;
    w->lifecycle = TRUE;
    gtk_window_get_position(GTK_WINDOW(widget), &w->x, &w->y);
    gtk_window_get_size(GTK_WINDOW(widget), &w->width, &w->height);
}

NGHandle ng_linux_window_get_content_view(NGHandle window) {
    return (NGHandle)main_vbox_of((GtkWidget*)window);
}

void ng_linux_window_set_title(NGHandle window, const char* title) {
    if (!GTK_IS_WINDOW(window) || !title) return;
    gtk_window_set_title(GTK_WINDOW(window), title);
}

int ng_linux_window_set_icon_rgba(NGHandle window, const unsigned char* rgba, unsigned int width, unsigned int height) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    if (!rgba || width == 0 || height == 0 || width > INT_MAX / 4 || height > INT_MAX) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    GdkPixbuf* pixbuf = gdk_pixbuf_new(GDK_COLORSPACE_RGB, TRUE, 8, (int)width, (int)height);
    if (!pixbuf) return NG_ERROR_PLATFORM_SPECIFIC;

    unsigned char* pixels = gdk_pixbuf_get_pixels(pixbuf);
    int row_stride = gdk_pixbuf_get_rowstride(pixbuf);
    size_t source_stride = (size_t)width * 4;
    for (unsigned int row = 0; row < height; ++row) {
        memcpy(pixels + (size_t)row * (size_t)row_stride, rgba + (size_t)row * source_stride, source_stride);
    }
    gtk_window_set_icon(GTK_WINDOW(window), pixbuf);
    g_object_unref(pixbuf);
    return NG_SUCCESS;
}

/* A tiled, maximized or fullscreen window keeps its size: a request sent now would come back
   when the window floats. */
static gboolean held_by_compositor(GtkWidget* window) {
    GdkWindow* gdk = gtk_widget_get_window(window);
    return gdk && (gdk_window_get_state(gdk) & NG_LINUX_UNSIZED_STATES);
}

void ng_linux_window_set_size(NGHandle window, int width, int height) {
    if (!GTK_IS_WINDOW(window) || held_by_compositor((GtkWidget*)window)) return;
    /* the size asked now replaces the placement's */
    ng_linux_window_state((GtkWidget*)window)->reasserts = 0;
    /* a canvas's first size would hold the window larger than asked */
    ng_linux_canvases_drop_first_size(window);
    gtk_window_resize(GTK_WINDOW(window), width, height);
}

int ng_linux_window_set_min_size(NGHandle window, int width, int height) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    if (width < 0 || height < 0) return NG_ERROR_INVALID_PARAMETER;
    GtkWidget* vbox = main_vbox_of((GtkWidget*)window);
    if (!vbox) return NG_ERROR_PLATFORM_SPECIFIC;
    gtk_widget_set_size_request(vbox, width ? width : -1, height ? height : -1);
    int current_w = 0, current_h = 0;
    gtk_window_get_size(GTK_WINDOW(window), &current_w, &current_h);
    if ((current_w < width || current_h < height) && !held_by_compositor(GTK_WIDGET(window))) {
        gtk_window_resize(GTK_WINDOW(window), current_w > width ? current_w : width,
                          current_h > height ? current_h : height);
    }
    return NG_SUCCESS;
}

void ng_linux_window_get_size(NGHandle window, int* width, int* height) {
    if (!GTK_IS_WINDOW(window) || !width || !height) return;
    gtk_window_get_size(GTK_WINDOW(window), width, height);
}

void ng_linux_window_set_position(NGHandle window, int x, int y) {
    if (!GTK_IS_WINDOW(window)) return;
    gtk_window_move(GTK_WINDOW(window), x, y);
}

void ng_linux_window_get_position(NGHandle window, int* x, int* y) {
    if (!GTK_IS_WINDOW(window) || !x || !y) return;
    gtk_window_get_position(GTK_WINDOW(window), x, y);
}

int ng_linux_window_refresh_rate(NGHandle window) {
    if (!GTK_IS_WIDGET(window)) return 0;
    GdkWindow* gdk = gtk_widget_get_window((GtkWidget*)window);
    GdkDisplay* display = gtk_widget_get_display((GtkWidget*)window);
    GdkMonitor* monitor = gdk && display ? gdk_display_get_monitor_at_window(display, gdk) : NULL;
    return monitor ? gdk_monitor_get_refresh_rate(monitor) : 0;
}

int ng_linux_window_request_attention(NGHandle window, int critical) {
    (void)critical;
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    if (!gtk_window_is_active(GTK_WINDOW(window))) gtk_window_set_urgency_hint(GTK_WINDOW(window), TRUE);
    return NG_SUCCESS;
}

int ng_linux_window_get_placement(NGHandle window, int* rect) {
    if (!GTK_IS_WINDOW(window) || !rect) return NG_ERROR_INVALID_HANDLE;
    GtkWindow* gtk = GTK_WINDOW(window);
    NgLinuxWindow* w = ng_linux_window_state((GtkWidget*)window);
    /* no configure came for a placement made after show: the window's own size is the answer */
    if (w->placement_pending && w->pending_width >= 0 && g_get_monotonic_time() >= w->pending_deadline) {
        end_placement(w);
        record_restored((GtkWidget*)window, w);
    }
    if (w->later) {
        /* the place to make on leaving fullscreen is the window's, whatever configures came since */
        memcpy(rect, w->later_rect, sizeof w->later_rect);
    } else if (w->has_restored) {
        memcpy(rect, w->restored, sizeof w->restored);
    } else {
        gtk_window_get_position(gtk, &rect[0], &rect[1]);
        gtk_window_get_size(gtk, &rect[2], &rect[3]);
    }
    GdkWindow* gdk = gtk_widget_get_window(GTK_WIDGET(window));
    GdkWindowState state = gdk ? gdk_window_get_state(gdk) : 0;
    /* a window manager that drops the maximized state under fullscreen brings it back after */
    gboolean maximized = gtk_window_is_maximized(gtk) ||
                         ((state & GDK_WINDOW_STATE_FULLSCREEN) && w->maximized_below_fullscreen);
    return (maximized ? 1 : 0) | ((state & GDK_WINDOW_STATE_ICONIFIED) ? 2 : 0);
}

/* Sway on XWayland can take the state while it is still floating the new window, and then leave the
   window at its old size. A fullscreen that keeps the wrong size for a moment is asked again, once. */
#define NG_LINUX_FULLSCREEN_TICK_MS 50
#define NG_LINUX_FULLSCREEN_TICKS 40
#define NG_LINUX_FULLSCREEN_STALE_TICKS 5

typedef struct {
    GtkWidget* window;
    int monitor;
    int ticks;
    int stale;
    gboolean leaving;
} FullscreenWatch;

static void ask_fullscreen(GtkWindow* gtk, int monitor) {
    if (monitor >= 0) {
        gtk_window_fullscreen_on_monitor(gtk, gtk_window_get_screen(gtk), monitor);
    } else {
        gtk_window_fullscreen(gtk);
    }
}

static gboolean watch_fullscreen(gpointer data) {
    FullscreenWatch* watch = data;
    GtkWindow* gtk = GTK_WINDOW(watch->window);
    GdkWindow* gdk = gtk_widget_get_window(watch->window);
    GdkDisplay* display = gtk_widget_get_display(watch->window);
    NgLinuxWindow* w = ng_linux_window_state(watch->window);
    gboolean done = !w || !gdk || !display || !w->fullscreen_wanted || ++watch->ticks > NG_LINUX_FULLSCREEN_TICKS;
    if (!done && watch->leaving) {
        ask_fullscreen(gtk, watch->monitor);
        done = TRUE;
    } else if (!done && (gdk_window_get_state(gdk) & GDK_WINDOW_STATE_FULLSCREEN)) {
        GdkMonitor* target = watch->monitor >= 0 ? gdk_display_get_monitor(display, watch->monitor)
                                                 : gdk_display_get_monitor_at_window(display, gdk);
        GdkRectangle rect = {0};
        int width = 0, height = 0;
        if (target) gdk_monitor_get_geometry(target, &rect);
        gtk_window_get_size(gtk, &width, &height);
        GdkMonitor* own = gdk_display_get_monitor_at_window(display, gdk);
        GdkRectangle own_rect = {0};
        if (own) gdk_monitor_get_geometry(own, &own_rect);
        gboolean fits = width == rect.width && height == rect.height;
        gboolean fits_own = width == own_rect.width && height == own_rect.height;
        if (!target || (fits && own == target)) {
            done = TRUE;
        } else if (++watch->stale < NG_LINUX_FULLSCREEN_STALE_TICKS) {
            return TRUE;
        } else if (fits || fits_own) {
            /* a window manager that fills the window's own monitor whatever is asked, which asking
               again does not change */
            g_warning("fullscreen on monitor %d: the window manager filled another monitor", watch->monitor);
            done = TRUE;
        } else {
            w->fullscreen_retry = TRUE;
            gtk_window_unfullscreen(gtk);
            watch->leaving = TRUE;
        }
    }
    if (done) {
        if (w && !watch->leaving) w->fullscreen_retry = FALSE;
        /* it never came: a placement held back for it has nothing to wait for */
        if (w && gdk && w->fullscreen_wanted && watch->ticks > NG_LINUX_FULLSCREEN_TICKS &&
            !(gdk_window_get_state(gdk) & GDK_WINDOW_STATE_FULLSCREEN)) {
            w->fullscreen_wanted = FALSE;
            place_later(watch->window, w);
        }
        g_object_unref(watch->window);
        g_free(watch);
    }
    return !done;
}

static gboolean on_x11(GtkWidget* widget) {
#ifdef GDK_WINDOWING_X11
    return GDK_IS_X11_DISPLAY(gtk_widget_get_display(widget));
#else
    (void)widget;
    return FALSE;
#endif
}

/* Fullscreen is the window manager's work, asked with _NET_WM_STATE_FULLSCREEN. On a bare X
   server nobody answers, and the window would stay as it is. */
static gboolean can_fullscreen(GtkWidget* widget) {
#ifdef GDK_WINDOWING_X11
    GdkScreen* screen = gtk_widget_get_screen(widget);
    if (on_x11(widget)) {
        return gdk_x11_screen_supports_net_wm_hint(screen, gdk_atom_intern_static_string("_NET_WM_STATE_FULLSCREEN"));
    }
#else
    (void)widget;
#endif
    return TRUE;
}

/* The window manager does the work and answers with a window-state event, which tells Rust; with
   none (a bare X server) it is refused. Leaving gives the old place and size back. */
int ng_linux_window_set_fullscreen(NGHandle window, int on, int monitor) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    GtkWidget* widget = (GtkWidget*)window;
    GtkWindow* gtk = GTK_WINDOW(window);
    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (!on) {
        w->fullscreen_wanted = FALSE;
        w->fullscreen_retry = FALSE;
        gtk_window_unfullscreen(gtk);
        /* never fullscreen, so no state event will come to make the placement held back for it */
        if (!ng_linux_window_is_fullscreen(window)) place_later(widget, w);
        return NG_SUCCESS;
    }
    GdkDisplay* display = gtk_widget_get_display(widget);
    if (monitor >= 0 && (!display || monitor >= gdk_display_get_n_monitors(display))) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    if (!can_fullscreen(widget)) return NG_ERROR_UNSUPPORTED;
    w->fullscreen_wanted = TRUE;
    /* gtk moves the window onto the monitor, and some X11 window managers then take that place
       for the one to go back to */
    if (monitor >= 0 && !w->later && w->has_restored && on_x11(widget) &&
        !ng_linux_window_is_fullscreen(window) && !gtk_window_is_maximized(gtk)) {
        memcpy(w->later_rect, w->restored, sizeof w->restored);
        w->later_maximize = FALSE;
        w->later = TRUE;
    }
    ask_fullscreen(gtk, monitor);
    if (gtk_widget_get_mapped(GTK_WIDGET(window))) {
        FullscreenWatch* watch = g_new0(FullscreenWatch, 1);
        watch->window = g_object_ref(window);
        watch->monitor = monitor;
        g_timeout_add(NG_LINUX_FULLSCREEN_TICK_MS, watch_fullscreen, watch);
    }
    return NG_SUCCESS;
}

int ng_linux_window_is_fullscreen(NGHandle window) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    GdkWindow* gdk = gtk_widget_get_window(GTK_WIDGET(window));
    return gdk && (gdk_window_get_state(gdk) & GDK_WINDOW_STATE_FULLSCREEN) ? 1 : 0;
}

/* Centered in the monitor's work area, the size cut to fit it. A maximized window goes back to its
   restored size there. */
int ng_linux_window_move_to_monitor(NGHandle window, int monitor) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    GtkWindow* gtk = GTK_WINDOW(window);
    GdkDisplay* display = gtk_widget_get_display(GTK_WIDGET(window));
    if (!display || monitor < 0 || monitor >= gdk_display_get_n_monitors(display)) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    if (ng_linux_window_is_fullscreen(window) == 1) return ng_linux_window_set_fullscreen(window, 1, monitor);
    GdkRectangle work;
    gdk_monitor_get_workarea(gdk_display_get_monitor(display, monitor), &work);
    NgLinuxWindow* w = ng_linux_window_state((GtkWidget*)window);
    gboolean maximized = gtk_window_is_maximized(gtk);
    int width = 0, height = 0;
    if (maximized && w->has_restored) {
        width = w->restored[2];
        height = w->restored[3];
    } else {
        gtk_window_get_size(gtk, &width, &height);
    }
    if (width > work.width) width = work.width;
    if (height > work.height) height = work.height;
    int centred[4] = {work.x + (work.width - width) / 2, work.y + (work.height - height) / 2, width, height};
    /* a placement keeps the window's own place and size wherever the window manager puts it */
    if (maximized) {
        place_window((GtkWidget*)window, centred, FALSE);
        return NG_SUCCESS;
    }
    gtk_window_resize(gtk, width, height);
    gtk_window_move(gtk, centred[0], centred[1]);
    return NG_SUCCESS;
}

/* A compositor that floats a new window late puts its first size back after the placement is
   answered. The window is checked for a while and asked again if it shows the size before the ask. */
static gboolean reassert_placement(gpointer data) {
    GtkWidget* widget = GTK_WIDGET(data);
    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (w && w->reasserts > 0) {
        w->reasserts--;
        int width = 0, height = 0;
        gtk_window_get_size(GTK_WINDOW(widget), &width, &height);
        if (!held_by_compositor(widget) && width == w->pending_from_width &&
            height == w->pending_from_height &&
            (width != w->pending_width || height != w->pending_height)) {
            /* GTK drops a request that is the same as its last one, so it goes to GDK */
            GdkWindow* gdk = gtk_widget_get_window(widget);
            if (gdk) {
                gdk_window_resize(gdk, gdk_window_get_width(gdk) + w->pending_width - width,
                                  gdk_window_get_height(gdk) + w->pending_height - height);
            }
        }
        return G_SOURCE_CONTINUE;
    }
    if (w) w->reassert_timer = 0;
    g_object_unref(widget);
    return G_SOURCE_REMOVE;
}

/* Puts the window at `rect`, maximized or not, and keeps `rect` as the restored one. */
static void place_window(GtkWidget* widget, const int* rect, int maximized) {
    GtkWindow* gtk = GTK_WINDOW(widget);
    int x = rect[0], y = rect[1];
    /* off every monitor now, as after unplugging one: put it on the primary one */
    GdkDisplay* display = gtk_widget_get_display(widget);
    GdkRectangle want = {x, y, rect[2], rect[3]};
    gboolean seen = FALSE;
    for (int i = 0; display && i < gdk_display_get_n_monitors(display); i++) {
        GdkRectangle area;
        gdk_monitor_get_workarea(gdk_display_get_monitor(display, i), &area);
        if (gdk_rectangle_intersect(&want, &area, NULL)) seen = TRUE;
    }
    GdkMonitor* primary = display ? gdk_display_get_primary_monitor(display) : NULL;
    if (!primary && display) primary = gdk_display_get_monitor(display, 0);
    if (!seen && primary) {
        GdkRectangle area;
        gdk_monitor_get_workarea(primary, &area);
        x = area.x;
        y = area.y;
    }
    int from_width = 0, from_height = 0;
    gtk_window_get_size(gtk, &from_width, &from_height);
    /* an unmaximize sent to a window that is not maximized makes the compositor answer with its
       own size, which would undo the resize below */
    if (gtk_window_is_maximized(gtk)) gtk_window_unmaximize(gtk);
    /* the size placed wins over a canvas's first size, which would hold the window larger */
    ng_linux_canvases_drop_first_size(widget);
    gtk_window_move(gtk, x, y);
    gtk_window_resize(gtk, rect[2], rect[3]);
    if (maximized) gtk_window_maximize(gtk);
    /* the rect asked for is the restored one, whatever the compositor makes of the request */
    NgLinuxWindow* w = ng_linux_window_state(widget);
    w->restored[0] = x;
    w->restored[1] = y;
    w->restored[2] = rect[2];
    w->restored[3] = rect[3];
    w->has_restored = TRUE;
    w->placement_pending = TRUE;
    w->pending_maximize = maximized != 0;
    /* -1: any size ends it, see placement_answered */
    gboolean mapped = gtk_widget_get_mapped(widget);
    w->pending_width = mapped ? rect[2] : -1;
    w->pending_height = rect[3];
    w->pending_from_width = from_width;
    w->pending_from_height = from_height;
    w->pending_deadline = g_get_monotonic_time() + NG_LINUX_PLACEMENT_WAIT_US;
    w->reasserts = mapped ? NG_LINUX_REASSERTS : 0;
    if (mapped && !w->reassert_timer) {
        w->reassert_timer = g_timeout_add(NG_LINUX_REASSERT_TICK_MS, reassert_placement, g_object_ref(widget));
    }
}

int ng_linux_window_set_placement(NGHandle window, const int* rect, int maximized) {
    if (!GTK_IS_WINDOW(window) || !rect) return NG_ERROR_INVALID_HANDLE;
    if (rect[2] <= 0 || rect[3] <= 0) return NG_ERROR_INVALID_PARAMETER;
    GtkWidget* widget = (GtkWidget*)window;
    NgLinuxWindow* w = ng_linux_window_state(widget);
    /* a window that is or will be fullscreen: the window manager drops a move and resize now, or
       shrinks the window under its fullscreen state. It is made when the window leaves. */
    if (gtk_widget_get_mapped(widget) && (w->fullscreen_wanted || ng_linux_window_is_fullscreen(window) == 1)) {
        memcpy(w->later_rect, rect, sizeof w->later_rect);
        w->later_maximize = maximized != 0;
        w->later = TRUE;
        memcpy(w->restored, rect, sizeof w->restored);
        w->has_restored = TRUE;
        w->maximized_below_fullscreen = maximized != 0;
        return NG_SUCCESS;
    }
    w->later = FALSE;
    /* not every window manager holds a window to its minimum */
    int least_width = 0, least_height = 0;
    GtkWidget* vbox = main_vbox_of(widget);
    if (vbox) gtk_widget_get_size_request(vbox, &least_width, &least_height);
    int placed[4] = {rect[0], rect[1], MAX(rect[2], least_width), MAX(rect[3], least_height)};
    place_window(widget, placed, maximized);
    return NG_SUCCESS;
}

/* gtk_window_close sends a delete event that GTK drops for any window but the modal sheet's.
   The event goes to the window's handlers from the loop instead, and the default is a destroy. */
static gboolean close_from_loop(gpointer data) {
    GtkWidget* widget = GTK_WIDGET(data);
    if (gtk_widget_get_realized(widget)) {
        GdkEvent* event = gdk_event_new(GDK_DELETE);
        event->any.window = g_object_ref(gtk_widget_get_window(widget));
        event->any.send_event = TRUE;
        gboolean handled = FALSE;
        g_signal_emit_by_name(widget, "delete-event", event, &handled);
        gdk_event_free(event);
        if (!handled) gtk_widget_destroy(widget);
    }
    g_object_unref(widget);
    return G_SOURCE_REMOVE;
}

void ng_linux_window_request_close(NGHandle window) {
    if (GTK_IS_WINDOW(window)) g_idle_add(close_from_loop, g_object_ref(window));
}

int ng_linux_window_is_focused(NGHandle window) {
    if (!GTK_IS_WINDOW(window)) return 0;
    return gtk_window_is_active(GTK_WINDOW(window)) ? 1 : 0;
}

int ng_linux_window_get_xcb_handle(NGHandle window, uint32_t* xcb_window, void** xcb_connection) {
    if (!GTK_IS_WIDGET(window) || !xcb_window || !xcb_connection) return 0;
    GdkWindow* gdk_window = gtk_widget_get_window((GtkWidget*)window);
    if (!gdk_window) return 0;
#if defined(GDK_WINDOWING_X11) && defined(AUREA_HAVE_X11_XCB)
    if (GDK_IS_X11_WINDOW(gdk_window)) {
        GdkDisplay* gdk_display = gdk_window_get_display(gdk_window);
        if (!gdk_display || !GDK_IS_X11_DISPLAY(gdk_display)) return 0;
        Display* xdisplay = gdk_x11_display_get_xdisplay(gdk_display);
        xcb_connection_t* connection = xdisplay ? XGetXCBConnection(xdisplay) : NULL;
        Window xid = gdk_x11_window_get_xid(gdk_window);
        if (!connection || xid == 0 || xid > UINT32_MAX) return 0;
        *xcb_window = (uint32_t)xid;
        *xcb_connection = connection;
        return 1;
    }
#endif
    return 0;
}

int ng_linux_window_get_wayland_handle(NGHandle window, void** surface, void** display) {
    if (!GTK_IS_WIDGET(window) || !surface || !display) return 0;
    GdkWindow* gdk_window = gtk_widget_get_window((GtkWidget*)window);
    if (!gdk_window) return 0;
#ifdef GDK_WINDOWING_WAYLAND
    if (GDK_IS_WAYLAND_WINDOW(gdk_window)) {
        GdkDisplay* gdk_display = gdk_window_get_display(gdk_window);
        if (!gdk_display) return 0;
        *surface = gdk_wayland_window_get_wl_surface(gdk_window);
        *display = gdk_wayland_display_get_wl_display(gdk_display);
        if (*surface == NULL || *display == NULL) return 0;
        return 1;
    }
#endif
    return 0;
}

int ng_linux_window_await_configure(NGHandle window, unsigned int timeout_ms) {
    if (!GTK_IS_WIDGET(window)) return 0;
    GtkWidget* widget = (GtkWidget*)window;
#ifdef GDK_WINDOWING_WAYLAND
    GdkWindow* gdk_window = gtk_widget_get_window(widget);
    if (!gdk_window || !GDK_IS_WAYLAND_WINDOW(gdk_window)) return 1;
    /* a hidden window gets no configure until it is shown */
    if (!gtk_widget_get_visible(widget)) return 0;
    NgLinuxWindow* w = ng_linux_window_state(widget);
    gint64 deadline = g_get_monotonic_time() + (gint64)timeout_ms * 1000;
    while (!w->configured && g_get_monotonic_time() < deadline) {
        if (!g_main_context_iteration(NULL, FALSE)) g_usleep(1000);
    }
    return w->configured ? 1 : 0;
#else
    (void)widget;
    (void)timeout_ms;
    return 1;
#endif
}

int ng_linux_window_set_cursor_rgba(NGHandle window, const unsigned char* rgba, unsigned int width, unsigned int height, unsigned int hot_x, unsigned int hot_y) {
    if (!GTK_IS_WIDGET(window) || !rgba || !width || !height || width > INT_MAX / 4 || height > INT_MAX ||
        hot_x >= width || hot_y >= height) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    GdkWindow* native = gtk_widget_get_window((GtkWidget*)window);
    if (!native) return NG_ERROR_INVALID_HANDLE;
    cairo_surface_t* image = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, (int)width, (int)height);
    if (cairo_surface_status(image) != CAIRO_STATUS_SUCCESS) {
        cairo_surface_destroy(image);
        return NG_ERROR_PLATFORM_SPECIFIC;
    }
    unsigned char* data = cairo_image_surface_get_data(image);
    int stride = cairo_image_surface_get_stride(image);
    for (unsigned int y = 0; y < height; y++) {
        uint32_t* dst = (uint32_t*)(data + (size_t)y * stride);
        for (unsigned int x = 0; x < width; x++) {
            const unsigned char* p = rgba + ((size_t)y * width + x) * 4;
            dst[x] = ((uint32_t)p[3] << 24) | ((uint32_t)((p[0] * p[3] + 127) / 255) << 16) |
                     ((uint32_t)((p[1] * p[3] + 127) / 255) << 8) | (uint32_t)((p[2] * p[3] + 127) / 255);
        }
    }
    int scale = MAX(1, gdk_window_get_scale_factor(native));
    cairo_surface_mark_dirty(image);
    cairo_surface_set_device_scale(image, scale, scale);
    GdkCursor* cursor = gdk_cursor_new_from_surface(gdk_window_get_display(native), image,
                                                    (double)hot_x / scale, (double)hot_y / scale);
    cairo_surface_destroy(image);
    if (!cursor) return NG_ERROR_PLATFORM_SPECIFIC;
    ng_linux_apply_cursor((GtkWidget*)window, cursor);
    g_object_unref(cursor);
    return NG_SUCCESS;
}

int ng_linux_window_set_cursor_icon(NGHandle window, int icon) {
    if (!GTK_IS_WIDGET(window)) return NG_ERROR_INVALID_HANDLE;
    GdkWindow* gdkWindow = gtk_widget_get_window((GtkWidget*)window);
    if (!gdkWindow) return NG_ERROR_INVALID_HANDLE;

    static const char* const names[] = {
        NULL, "pointer", "text", "crosshair", "move",
        "ew-resize", "ns-resize", "not-allowed", "wait",
        "nwse-resize", "nesw-resize",
    };
    int count = (int)(sizeof(names) / sizeof(names[0]));
    const char* name = (icon > 0 && icon < count) ? names[icon] : NULL;
    if (!name) {
        ng_linux_apply_cursor((GtkWidget*)window, NULL);
        return NG_SUCCESS;
    }

    GdkCursor* cursor = gdk_cursor_new_from_name(gdk_window_get_display(gdkWindow), name);
    if (!cursor) return NG_ERROR_PLATFORM_SPECIFIC;
    ng_linux_apply_cursor((GtkWidget*)window, cursor);
    g_object_unref(cursor);
    return NG_SUCCESS;
}

int ng_linux_window_set_cursor_visible(NGHandle window, int visible) {
    if (!GTK_IS_WIDGET(window)) return NG_ERROR_INVALID_HANDLE;
    GdkWindow* gdkWindow = gtk_widget_get_window((GtkWidget*)window);
    if (!gdkWindow) return NG_ERROR_INVALID_HANDLE;

    if (visible) {
        ng_linux_apply_cursor((GtkWidget*)window, NULL);
        return NG_SUCCESS;
    }

    GdkDisplay* display = gdk_window_get_display(gdkWindow);
    if (!display) return NG_ERROR_PLATFORM_SPECIFIC;

    GdkCursor* cursor = gdk_cursor_new_for_display(display, GDK_BLANK_CURSOR);
    if (!cursor) return NG_ERROR_PLATFORM_SPECIFIC;
    ng_linux_apply_cursor((GtkWidget*)window, cursor);
    g_object_unref(cursor);
    return NG_SUCCESS;
}

/* A grab that fails leaves the window as it was. */
int ng_linux_window_set_cursor_grab(NGHandle window, int mode) {
    if (!GTK_IS_WIDGET(window)) return NG_ERROR_INVALID_HANDLE;
    GtkWidget* widget = (GtkWidget*)window;
    GdkWindow* gdkWindow = gtk_widget_get_window(widget);
    if (!gdkWindow) return NG_ERROR_INVALID_HANDLE;
    GdkDisplay* display = gdk_window_get_display(gdkWindow);
    if (!display) return NG_ERROR_PLATFORM_SPECIFIC;
    GdkSeat* seat = gdk_display_get_default_seat(display);
    if (!seat) return NG_ERROR_PLATFORM_SPECIFIC;

    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (mode == 0) {
        gdk_seat_ungrab(seat);
    } else {
        GdkGrabStatus status = gdk_seat_grab(seat, gdkWindow, GDK_SEAT_CAPABILITY_POINTER, TRUE,
                                             NULL, NULL, NULL, NULL);
        if (status != GDK_GRAB_SUCCESS) return NG_ERROR_PLATFORM_SPECIFIC;
    }
    w->grab_mode = mode;
    w->mouse_known = FALSE;
    return NG_SUCCESS;
}

