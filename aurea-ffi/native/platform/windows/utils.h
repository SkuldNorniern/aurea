#ifndef NATIVE_GUI_WINDOWS_UTILS_H
#define NATIVE_GUI_WINDOWS_UTILS_H

#include <windows.h>
#include <commctrl.h>
#include "common/platform_api.h"

/* __declspec(thread) is ignored by MinGW-w64 GCC and clang. */
#ifdef _MSC_VER
#define AUREA_THREAD_LOCAL __declspec(thread)
#else
#define AUREA_THREAD_LOCAL _Thread_local
#endif

#ifdef __cplusplus
extern "C" {
#endif

int ng_windows_init(void);
void ng_windows_cleanup(void);
int ng_windows_run(void);
int ng_windows_poll_events(void);
int ng_windows_wait_events(long long timeout_us);
void ng_windows_request_frame(void);
#define AUREA_FRAME_TIMER_ID 0xA0E2
void ng_windows_modal_begin(HWND hwnd);
void ng_windows_modal_end(HWND hwnd);
void ng_windows_modal_tick(void);
void ng_windows_display_changed(void);
double ng_windows_logical(HWND hwnd, int physical);
void ng_windows_fit_content(HWND window);
unsigned int ng_windows_window_refresh_hz(void);
void ng_windows_present(void);
BOOL ng_windows_is_initialized(void);
/* Whether the loop has run its first turn, which draws the first frame. What a window can do
   without until then waits for it. */
BOOL ng_windows_settled(void);
const wchar_t* ng_windows_get_class_name(void);
void ng_windows_send_memory_warning(void);
wchar_t* ng_windows_utf8_to_wide(const char* utf8);
/* `name` from `module`, loading it if needed; NULL on systems without it. */
FARPROC ng_windows_api(const char* module, const char* name);
/* The activation context for common controls 6, from shell32; INVALID_HANDLE_VALUE when missing. */
HANDLE ng_windows_common_controls_v6(void);
/* comctl32 calls, looked up in the v6 DLL at run time so the app never imports v5. */
BOOL WINAPI ng_windows_set_subclass(HWND hwnd, SUBCLASSPROC proc, UINT_PTR id, DWORD_PTR data);
BOOL WINAPI ng_windows_get_subclass(HWND hwnd, SUBCLASSPROC proc, UINT_PTR id, DWORD_PTR* data);
BOOL WINAPI ng_windows_remove_subclass(HWND hwnd, SUBCLASSPROC proc, UINT_PTR id);
LRESULT WINAPI ng_windows_def_subclass(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam);
BOOL ng_windows_init_common_controls(DWORD classes);
/* Every thread that makes controls needs this before it does. */
void ng_windows_activate_controls_v6(void);
char* ng_windows_wide_to_utf8(const wchar_t* wide, int len);
char* ng_windows_window_text(HWND hwnd);
int ng_windows_set_window_text(HWND hwnd, const char* utf8);
/* `utf8` with each `&` doubled, so buttons show it instead of underlining; the caller frees it. */
char* ng_windows_escape_mnemonics(const char* utf8);
/* Moves focus to the next or previous tab stop under `root` for a Tab press; 0 when the control keeps the key. */
int ng_windows_tab_focus(HWND root, HWND focus, int back, int ctrl);
/* Clicks a focused push button for Enter, as GTK and macOS do; 0 for anything else. */
int ng_windows_enter_clicks(HWND focus);
void ng_windows_register_scale_callback(HWND hwnd, ScaleFactorCallback callback);
void ng_windows_register_lifecycle_callback(HWND hwnd);
int ng_windows_window_set_shortcuts(NGHandle window, const unsigned int* keycodes, const unsigned int* modifiers, int count);
int ng_windows_take_shortcut(HWND root, WPARAM vk);

unsigned int ng_windows_modifiers(void);

/* NG_KEYBOARD_* bits, for the focused window of this thread. */
unsigned int ng_windows_keyboard_state(void);

int ng_windows_reduced_motion(void);
void ng_windows_double_click(unsigned int* ms, float* distance);
int ng_windows_prefers_dark(void);
void ng_windows_beep(void);
/* Whether ng_windows_set_native_font gave one. */
BOOL ng_windows_has_native_font(void);
int ng_windows_set_native_font(const char* family, float size, int weight, int italic);
int ng_windows_add_native_font(const unsigned char* data, size_t len);
int ng_windows_wheel_lines(void);
int ng_windows_locales(char* buf, int cap);

#ifdef __cplusplus
}
#endif

#endif

