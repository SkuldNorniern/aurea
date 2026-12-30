#ifndef NATIVE_GUI_LINUX_UTILS_H
#define NATIVE_GUI_LINUX_UTILS_H

#include <gtk/gtk.h>

#ifdef __cplusplus
extern "C" {
#endif

int ng_linux_init(void);
void ng_linux_cleanup(void);
int ng_linux_run(void);
int ng_linux_poll_events(void);
int ng_linux_wait_events(long long timeout_us);
void ng_linux_request_frame(void);

int ng_linux_reduced_motion(void);
void ng_linux_double_click(unsigned int* ms, float* distance);
int ng_linux_prefers_dark(void);
void ng_linux_beep(void);
int ng_linux_set_native_font(const char* family, float size, int weight, int italic);
int ng_linux_add_native_font(const unsigned char* data, size_t len);
void ng_linux_apply_native_font(void);

#ifdef __cplusplus
}
#endif

#endif

