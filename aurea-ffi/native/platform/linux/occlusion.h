#ifndef NG_LINUX_OCCLUSION_H
#define NG_LINUX_OCCLUSION_H

#include <gtk/gtk.h>

/* As ng_platform_window_occlusion returns it. */
int ng_linux_occlusion_of(GtkWidget* window);
/* Tells the window when that has changed. */
void ng_linux_check_occlusion(GtkWidget* window);
/* Starts to look at what the windows of other apps do, once there is a display. X11 only. */
void ng_linux_watch_stacking(void);

#endif
