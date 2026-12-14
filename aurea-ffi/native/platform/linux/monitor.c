#include "monitor.h"
#include "window_state.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"
#include <gtk/gtk.h>
#include <string.h>

static GdkDisplay* display_of(void) {
    return gdk_display_get_default();
}

static void monitors_changed(GdkDisplay* display, GdkMonitor* monitor, gpointer data) {
    (void)display;
    (void)monitor;
    (void)data;
    /* the list holds no references and a callback may drop any window, so hold them all */
    GList* windows = gtk_window_list_toplevels();
    for (GList* at = windows; at; at = at->next) g_object_ref(at->data);
    for (GList* at = windows; at; at = at->next) {
        GtkWidget* window = GTK_WIDGET(at->data);
        NgLinuxWindow* state = ng_linux_window_find(window);
        if (state && state->lifecycle) ng_invoke_lifecycle_callback((void*)window, 17);
    }
    g_list_free_full(windows, g_object_unref);
}

void ng_linux_watch_monitors(void) {
    static gboolean watching = FALSE;
    GdkDisplay* display = display_of();
    if (watching || !display) return;
    watching = TRUE;
    g_signal_connect(display, "monitor-added", G_CALLBACK(monitors_changed), NULL);
    g_signal_connect(display, "monitor-removed", G_CALLBACK(monitors_changed), NULL);
}

int ng_linux_monitor_count(void) {
    GdkDisplay* display = display_of();
    ng_linux_watch_monitors();
    return display ? gdk_display_get_n_monitors(display) : 0;
}

int ng_linux_monitor_get(int index, int* rects, float* scale, char* name, int name_cap) {
    GdkDisplay* display = display_of();
    if (!display || !rects || !scale || index < 0 || index >= gdk_display_get_n_monitors(display)) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    GdkMonitor* monitor = gdk_display_get_monitor(display, index);
    if (!monitor) return NG_ERROR_PLATFORM_SPECIFIC;
    GdkRectangle geometry, work;
    gdk_monitor_get_geometry(monitor, &geometry);
    gdk_monitor_get_workarea(monitor, &work);
    rects[0] = geometry.x;
    rects[1] = geometry.y;
    rects[2] = geometry.width;
    rects[3] = geometry.height;
    rects[4] = work.x;
    rects[5] = work.y;
    rects[6] = work.width;
    rects[7] = work.height;
    *scale = (float)gdk_monitor_get_scale_factor(monitor);
    if (name && name_cap > 0) {
        const char* model = gdk_monitor_get_model(monitor);
        g_strlcpy(name, model ? model : "", (gsize)name_cap);
    }
    GdkMonitor* primary = gdk_display_get_primary_monitor(display);
    /* with no primary named, the first one counts */
    return (primary ? monitor == primary : index == 0) ? 1 : 0;
}

int ng_linux_window_monitor(NGHandle window) {
    if (!GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    GdkDisplay* display = display_of();
    GdkWindow* gdk = gtk_widget_get_window(GTK_WIDGET(window));
    /* not shown yet: the monitor it will open on is the primary one */
    GdkMonitor* monitor = gdk && display ? gdk_display_get_monitor_at_window(display, gdk) : NULL;
    if (!monitor && display) monitor = gdk_display_get_primary_monitor(display);
    for (int i = 0; display && i < gdk_display_get_n_monitors(display); i++) {
        if (gdk_display_get_monitor(display, i) == monitor) return i;
    }
    return display && gdk_display_get_n_monitors(display) > 0 ? 0 : NG_ERROR_PLATFORM_SPECIFIC;
}
