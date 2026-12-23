/* A window whose title bar the app draws, and what a title bar does to its window. */
#include "chrome.h"
#include "window.h"
#include "window_state.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"

/* How near the window's edge a press resizes it, and how far along it a corner reaches. */
#define EDGE 5
#define CORNER 14

int ng_linux_window_set_title_bar(NGHandle window, int custom) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    ng_linux_window_state((GtkWidget*)window)->custom_bar = custom != 0;
    gtk_window_set_decorated(GTK_WINDOW(window), !custom);
    return NG_SUCCESS;
}

/* The window manager takes the pointer, and the release with it. */
static void hand_over(NgLinuxWindow* w) {
    w->pointer.held = 0;
}

static int start_move(GtkWidget* widget) {
    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (!gtk_widget_get_mapped(widget) || !w->last.valid) return NG_ERROR_PLATFORM_SPECIFIC;
    hand_over(w);
    gtk_window_begin_move_drag(GTK_WINDOW(widget), 1, (int)w->last.x, (int)w->last.y, w->last.time);
    return NG_SUCCESS;
}

static int window_menu(GtkWidget* widget) {
    GdkWindow* gdk = gtk_widget_get_window(widget);
    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (!gdk || !w->last.valid) return NG_ERROR_PLATFORM_SPECIFIC;
    GdkSeat* seat = gdk_display_get_default_seat(gdk_window_get_display(gdk));
    GdkDevice* pointer = seat ? gdk_seat_get_pointer(seat) : NULL;
    if (!pointer) return NG_ERROR_PLATFORM_SPECIFIC;
    GdkEvent* event = gdk_event_new(GDK_BUTTON_PRESS);
    event->button.window = g_object_ref(gdk);
    event->button.time = w->last.time;
    event->button.button = 3;
    event->button.x_root = w->last.x;
    event->button.y_root = w->last.y;
    gdk_window_get_device_position_double(gdk, pointer, &event->button.x, &event->button.y, NULL);
    gdk_event_set_device(event, pointer);
    gboolean shown = gdk_window_show_window_menu(gdk, event);
    gdk_event_free(event);
    if (shown) hand_over(w);
    return shown ? NG_SUCCESS : NG_ERROR_UNSUPPORTED;
}

int ng_linux_window_command(NGHandle window, int command) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    GtkWindow* gtk = GTK_WINDOW(window);
    switch (command) {
        case NG_WINDOW_MOVE: return start_move((GtkWidget*)window);
        case NG_WINDOW_MINIMIZE: gtk_window_iconify(gtk); return NG_SUCCESS;
        case NG_WINDOW_MAXIMIZE: gtk_window_maximize(gtk); return NG_SUCCESS;
        case NG_WINDOW_RESTORE: gtk_window_unmaximize(gtk); return NG_SUCCESS;
        case NG_WINDOW_MENU: return window_menu((GtkWidget*)window);
        default: return NG_ERROR_INVALID_PARAMETER;
    }
}

/* One more than the GdkWindowEdge at that place of `window`, 0 for none. */
static int edge_at(GtkWidget* window, GdkWindow* from, double x, double y) {
    NgLinuxWindow* w = ng_linux_window_state(window);
    GdkWindow* top = gtk_widget_get_window(window);
    if (!w->custom_bar || !top || !gtk_window_get_resizable(GTK_WINDOW(window))) return 0;
    const GdkWindowState fixed = GDK_WINDOW_STATE_MAXIMIZED | GDK_WINDOW_STATE_FULLSCREEN;
    if (gdk_window_get_state(top) & fixed) return 0;
    while (from && from != top) {
        gdk_window_coords_to_parent(from, x, y, &x, &y);
        from = gdk_window_get_parent(from);
    }
    int width = gdk_window_get_width(top), height = gdk_window_get_height(top);
    if (x >= EDGE && y >= EDGE && x < width - EDGE && y < height - EDGE) return 0;
    int column = x < CORNER ? 0 : x >= width - CORNER ? 2 : 1;
    int row = y < CORNER ? 0 : y >= height - CORNER ? 2 : 1;
    static const int edges[3][3] = {
        {GDK_WINDOW_EDGE_NORTH_WEST + 1, GDK_WINDOW_EDGE_NORTH + 1, GDK_WINDOW_EDGE_NORTH_EAST + 1},
        {GDK_WINDOW_EDGE_WEST + 1, 0, GDK_WINDOW_EDGE_EAST + 1},
        {GDK_WINDOW_EDGE_SOUTH_WEST + 1, GDK_WINDOW_EDGE_SOUTH + 1, GDK_WINDOW_EDGE_SOUTH_EAST + 1},
    };
    return edges[row][column];
}

gboolean ng_linux_chrome_press(GtkWidget* window, GdkEventButton* event) {
    if (event->button != 1) return FALSE;
    int edge = edge_at(window, event->window, event->x, event->y);
    if (!edge) return FALSE;
    gtk_window_begin_resize_drag(GTK_WINDOW(window), (GdkWindowEdge)(edge - 1), 1,
                                 (int)event->x_root, (int)event->y_root, event->time);
    return TRUE;
}

static void show_edge(GtkWidget* window, NgLinuxWindow* w) {
    static const char* const names[] = {
        "nw-resize", "n-resize", "ne-resize", "w-resize", "e-resize", "sw-resize", "s-resize", "se-resize",
    };
    GdkWindow* gdk = gtk_widget_get_window(window);
    if (!gdk) return;
    if (!w->edge) {
        gdk_window_set_cursor(gdk, w->cursor);
        return;
    }
    GdkCursor* cursor = gdk_cursor_new_from_name(gdk_window_get_display(gdk), names[w->edge - 1]);
    gdk_window_set_cursor(gdk, cursor);
    if (cursor) g_object_unref(cursor);
}

gboolean ng_linux_chrome_motion(GtkWidget* window, GdkEventMotion* event) {
    NgLinuxWindow* w = ng_linux_window_state(window);
    /* a drag that began in the content goes on over the edge */
    int edge = w->pointer.held ? 0 : edge_at(window, event->window, event->x, event->y);
    if (edge == w->edge) return edge != 0;
    gboolean crossed = !edge != !w->edge;
    w->edge = edge;
    show_edge(window, w);
    if (crossed) ng_invoke_cursor_entered((void*)window, edge == 0);
    return edge != 0;
}

void ng_linux_apply_cursor(GtkWidget* window, GdkCursor* cursor) {
    NgLinuxWindow* w = ng_linux_window_state(window);
    g_set_object(&w->cursor, cursor);
    GdkWindow* gdk = gtk_widget_get_window(window);
    if (gdk && !w->edge) gdk_window_set_cursor(gdk, cursor);
}
