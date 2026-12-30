#include "raw.h"
#include "window_state.h"
#include "common/rust_callbacks.h"
#include <gdk/gdkx.h>
#include <math.h>

/* Locked: deltas between root positions, and on X11 the pointer put back in the window's middle
   once it strays, so it never stops at a screen edge. Wayland ignores warps. */
void ng_linux_raw_motion(GtkWidget* widget, GdkEventMotion* event) {
    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (w->grab_mode != 2) return;
    double x = event->x_root;
    double y = event->y_root;
    if (w->mouse_known && (x != w->mouse_x || y != w->mouse_y)) {
        ng_invoke_raw_mouse_motion((void*)widget, x - w->mouse_x, y - w->mouse_y,
                                   ng_linux_event_age((GdkEvent*)event));
    }
    w->mouse_known = TRUE;
    w->mouse_x = x;
    w->mouse_y = y;

    GdkWindow* window = gtk_widget_get_window(widget);
    GdkDevice* device = gdk_event_get_device((GdkEvent*)event);
    if (!window || !device || !GDK_IS_X11_DISPLAY(gdk_window_get_display(window))) return;
    int width = gdk_window_get_width(window);
    int height = gdk_window_get_height(window);
    int mid_x = 0;
    int mid_y = 0;
    gdk_window_get_root_coords(window, width / 2, height / 2, &mid_x, &mid_y);
    if (fabs(x - mid_x) < width / 4.0 && fabs(y - mid_y) < height / 4.0) return;
    gdk_device_warp(device, gdk_window_get_screen(window), mid_x, mid_y);
    w->mouse_x = mid_x;
    w->mouse_y = mid_y;
}
