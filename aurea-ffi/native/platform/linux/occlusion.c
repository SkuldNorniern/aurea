/* How much of a window shows. X11 lists every window from the bottom up, so the ones above are cut
 * out of this one's rect. Wayland tells an app nothing about other windows, and GTK 3 does not pass
 * on that a window is suspended: there only minimized and hidden are known. */
#include "occlusion.h"
#include "window_state.h"
#include "common/rust_callbacks.h"
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <gdk/gdkx.h>

enum { SHOWN = 0, PARTLY = 1, COVERED = 2 };

/* Windows of other apps move in many small steps: look once per this time. */
#define NG_LINUX_STACK_SETTLE_MS 100
#define ANY_DESKTOP 0xFFFFFFFFul

typedef struct {
    Display* x;
    Window root;
    unsigned long desktop;
} Desk;

/* A property of 32-bit values, or NULL. Free with XFree. */
static unsigned long* values_of(const Desk* s, Window window, const char* name, Atom type, unsigned long* count) {
    Atom actual;
    int format;
    unsigned long left;
    unsigned char* data = NULL;
    *count = 0;
    int status = XGetWindowProperty(s->x, window, XInternAtom(s->x, name, False), 0, 65536, False, type,
                                    &actual, &format, count, &left, &data);
    if (status == Success && data && format == 32 && *count > 0) return (unsigned long*)data;
    if (data) XFree(data);
    *count = 0;
    return NULL;
}

static unsigned long value_of(const Desk* s, Window window, const char* name, unsigned long otherwise) {
    unsigned long count;
    unsigned long* values = values_of(s, window, name, XA_CARDINAL, &count);
    if (!values) return otherwise;
    unsigned long value = values[0] & 0xFFFFFFFFul;
    XFree(values);
    return value;
}

/* Adds `sign` times the property's left, right, top and bottom to the sides of `rect`. */
static void grow(const Desk* s, Window window, const char* name, int sign, cairo_rectangle_int_t* rect) {
    unsigned long count;
    unsigned long* sides = values_of(s, window, name, XA_CARDINAL, &count);
    if (!sides) return;
    if (count >= 4) {
        int left = sign * (int)sides[0], right = sign * (int)sides[1];
        int top = sign * (int)sides[2], bottom = sign * (int)sides[3];
        rect->x -= left;
        rect->y -= top;
        rect->width += left + right;
        rect->height += top + bottom;
    }
    XFree(sides);
}

static gboolean on_desktop(const Desk* s, Window window) {
    unsigned long desktop = value_of(s, window, "_NET_WM_DESKTOP", ANY_DESKTOP);
    return desktop == ANY_DESKTOP || s->desktop == ANY_DESKTOP || desktop == s->desktop;
}

static gboolean minimized(const Desk* s, Window window) {
    unsigned long count;
    unsigned long* states = values_of(s, window, "_NET_WM_STATE", XA_ATOM, &count);
    Atom hidden = XInternAtom(s->x, "_NET_WM_STATE_HIDDEN", False);
    gboolean found = FALSE;
    for (unsigned long i = 0; i < count; i++) found = found || states[i] == hidden;
    if (states) XFree(states);
    return found;
}

/* The rect of a window that is on screen, in pixels of the root window. */
static gboolean place_of(const Desk* s, Window window, XWindowAttributes* attributes, cairo_rectangle_int_t* rect) {
    Window child;
    if (!XGetWindowAttributes(s->x, window, attributes) || attributes->map_state != IsViewable) return FALSE;
    if (!on_desktop(s, window) || minimized(s, window)) return FALSE;
    if (!XTranslateCoordinates(s->x, window, s->root, 0, 0, &rect->x, &rect->y, &child)) return FALSE;
    rect->width = attributes->width;
    rect->height = attributes->height;
    return TRUE;
}

/* Takes what the window hides out of `shown`. */
static void cut(const Desk* s, Window above, cairo_region_t* shown) {
    XWindowAttributes attributes;
    cairo_rectangle_int_t rect;
    if (!place_of(s, above, &attributes, &rect)) return;
    if (value_of(s, above, "_NET_WM_WINDOW_OPACITY", 0xFFFFFFFFul) < 0xFFFFFFFFul) return;
    unsigned long count;
    unsigned long* opaque = values_of(s, above, "_NET_WM_OPAQUE_REGION", XA_CARDINAL, &count);
    if (opaque) {
        for (unsigned long i = 0; i + 4 <= count; i += 4) {
            cairo_rectangle_int_t part = {
                rect.x + (int)opaque[i], rect.y + (int)opaque[i + 1], (int)opaque[i + 2], (int)opaque[i + 3]};
            cairo_region_subtract_rectangle(shown, &part);
        }
        XFree(opaque);
    } else if (attributes.depth < 32) {
        grow(s, above, "_NET_FRAME_EXTENTS", 1, &rect);
        cairo_region_subtract_rectangle(shown, &rect);
    }
}

static long long area_of(const cairo_region_t* region) {
    long long area = 0;
    for (int i = 0; i < cairo_region_num_rectangles(region); i++) {
        cairo_rectangle_int_t rect;
        cairo_region_get_rectangle(region, i, &rect);
        area += (long long)rect.width * rect.height;
    }
    return area;
}

static int level_of(long long visible, long long total) {
    if (total <= 0 || visible * 1000 >= total * 999) return SHOWN;
    return visible * 1000 <= total ? COVERED : PARTLY;
}

static int measure(const Desk* s, Window own) {
    XWindowAttributes attributes;
    cairo_rectangle_int_t rect;
    if (!on_desktop(s, own)) return COVERED;
    if (!place_of(s, own, &attributes, &rect)) return SHOWN;
    /* GTK's own shadow around a window without a system frame */
    grow(s, own, "_GTK_FRAME_EXTENTS", -1, &rect);
    XWindowAttributes root;
    unsigned long count;
    unsigned long* stack = values_of(s, s->root, "_NET_CLIENT_LIST_STACKING", XA_WINDOW, &count);
    /* no window manager to say what is above */
    if (!stack || !XGetWindowAttributes(s->x, s->root, &root)) {
        if (stack) XFree(stack);
        return SHOWN;
    }
    cairo_rectangle_int_t screen = {0, 0, root.width, root.height};
    cairo_region_t* shown = cairo_region_create_rectangle(&rect);
    cairo_region_intersect_rectangle(shown, &screen);
    unsigned long at = 0;
    while (at < count && stack[at] != own) at++;
    for (at++; at < count && !cairo_region_is_empty(shown); at++) cut(s, stack[at], shown);
    XFree(stack);
    int level = level_of(area_of(shown), (long long)rect.width * rect.height);
    cairo_region_destroy(shown);
    return level;
}

int ng_linux_occlusion_of(GtkWidget* window) {
    if (!GTK_IS_WIDGET(window) || !gtk_widget_get_visible(window)) return COVERED;
    GdkWindow* gdk = gtk_widget_get_window(window);
    if (!gdk) return SHOWN;
    if (gdk_window_get_state(gdk) & GDK_WINDOW_STATE_ICONIFIED) return COVERED;
    GdkDisplay* display = gdk_window_get_display(gdk);
    if (!GDK_IS_X11_DISPLAY(display)) return SHOWN;
    Desk screen = {gdk_x11_display_get_xdisplay(display), gdk_x11_get_default_root_xwindow(), ANY_DESKTOP};
    /* a window of another app may go while it is asked about */
    gdk_x11_display_error_trap_push(display);
    screen.desktop = value_of(&screen, screen.root, "_NET_CURRENT_DESKTOP", ANY_DESKTOP);
    int level = measure(&screen, gdk_x11_window_get_xid(gdk));
    gdk_x11_display_error_trap_pop_ignored(display);
    return level;
}

void ng_linux_check_occlusion(GtkWidget* window) {
    NgLinuxWindow* state = ng_linux_window_find(window);
    if (!state || !state->lifecycle) return;
    int now = ng_linux_occlusion_of(window);
    if (now == state->occlusion) return;
    state->occlusion = now;
    ng_invoke_lifecycle_callback((void*)window, 13 + (unsigned int)now);
}

static guint look_source = 0;

static gboolean look(gpointer data) {
    (void)data;
    look_source = 0;
    /* a callback may drop any window, so hold them all */
    GList* windows = gtk_window_list_toplevels();
    for (GList* at = windows; at; at = at->next) g_object_ref(at->data);
    for (GList* at = windows; at; at = at->next) ng_linux_check_occlusion(GTK_WIDGET(at->data));
    g_list_free_full(windows, g_object_unref);
    return G_SOURCE_REMOVE;
}

static GdkFilterReturn on_root_event(GdkXEvent* event, GdkEvent* made, gpointer data) {
    (void)made;
    (void)data;
    const XEvent* x = (const XEvent*)event;
    const XPropertyEvent* property = &x->xproperty;
    Atom stacking = gdk_x11_get_xatom_by_name("_NET_CLIENT_LIST_STACKING");
    Atom desktop = gdk_x11_get_xatom_by_name("_NET_CURRENT_DESKTOP");
    gboolean matters = x->type == ConfigureNotify || x->type == MapNotify || x->type == UnmapNotify ||
        (x->type == PropertyNotify && (property->atom == stacking || property->atom == desktop));
    if (matters && !look_source) look_source = g_timeout_add(NG_LINUX_STACK_SETTLE_MS, look, NULL);
    return GDK_FILTER_CONTINUE;
}

void ng_linux_watch_stacking(void) {
    static gboolean watching = FALSE;
    GdkDisplay* display = gdk_display_get_default();
    if (watching || !display || !GDK_IS_X11_DISPLAY(display)) return;
    watching = TRUE;
    GdkWindow* root = gdk_get_default_root_window();
    Display* x = gdk_x11_display_get_xdisplay(display);
    XWindowAttributes attributes;
    if (!XGetWindowAttributes(x, gdk_x11_window_get_xid(root), &attributes)) return;
    XSelectInput(x, gdk_x11_window_get_xid(root),
                 attributes.your_event_mask | PropertyChangeMask | SubstructureNotifyMask);
    gdk_window_add_filter(root, on_root_event, NULL);
}
