#include "windows.h"
#include "windows/utils.h"
#include "windows/window.h"
#include "windows/menu.h"
#include "windows/elements.h"
#include "windows/drop.h"
#include "windows/pen.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"
#include <windows.h>
#include <dwmapi.h>
#include <stdio.h>

#ifndef CREATE_WAITABLE_TIMER_HIGH_RESOLUTION
#define CREATE_WAITABLE_TIMER_HIGH_RESOLUTION 0x00000002
#endif

static HANDLE g_frame_event = NULL;
static HANDLE g_frame_timer = NULL;
static HANDLE g_wait_timer = NULL;
static BOOL g_timer_armed = FALSE;
static BOOL g_frame_pending = FALSE;
static BOOL g_in_frame = FALSE;
static LONGLONG g_qpc_freq = 0;
static LONGLONG g_frame_interval = 0;
static LONGLONG g_next_frame = 0;
static HANDLE g_memory_notification = NULL;
static BOOL g_memory_low = FALSE;

#define AUREA_MESSAGE_BATCH 64
#define AUREA_MESSAGE_BUDGET_US 2000

void ng_windows_request_frame(void) {
    if (g_frame_event) SetEvent(g_frame_event);
}

static LONGLONG ng_windows_now(void) {
    LARGE_INTEGER t;
    QueryPerformanceCounter(&t);
    return t.QuadPart;
}

static DWORD ng_windows_refresh_hz(void) {
    DWORD hz = ng_windows_window_refresh_hz();
    if (hz > 0) return hz;
    DEVMODEW mode;
    ZeroMemory(&mode, sizeof(mode));
    mode.dmSize = sizeof(mode);
    if (EnumDisplaySettingsW(NULL, ENUM_CURRENT_SETTINGS, &mode) && mode.dmDisplayFrequency > 1) {
        return mode.dmDisplayFrequency;
    }
    return 60;
}

void ng_windows_display_changed(void) {
    if (g_qpc_freq > 0) g_frame_interval = g_qpc_freq / ng_windows_refresh_hz();
}

static BOOL ng_windows_drain_messages(void) {
    if (g_qpc_freq <= 0) {
        LARGE_INTEGER freq;
        QueryPerformanceFrequency(&freq);
        g_qpc_freq = freq.QuadPart;
    }
    LONGLONG start = ng_windows_now();
    LONGLONG budget = g_qpc_freq * AUREA_MESSAGE_BUDGET_US / 1000000;
    MSG msg;
    for (int handled = 0; handled < AUREA_MESSAGE_BATCH; handled++) {
        if (!PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) break;
        if (msg.message == WM_QUIT) return FALSE;
        if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN) {
            HWND root = GetAncestor(msg.hwnd, GA_ROOT);
            if (root && root != msg.hwnd && ng_windows_take_shortcut(root, msg.wParam)) continue;
            if (msg.message == WM_KEYDOWN && msg.wParam == VK_TAB &&
                ng_windows_tab_focus(root, msg.hwnd, GetKeyState(VK_SHIFT) < 0,
                                     GetKeyState(VK_CONTROL) < 0)) {
                continue;
            }
            if (msg.message == WM_KEYDOWN && msg.wParam == VK_RETURN && root != msg.hwnd &&
                ng_windows_enter_clicks(msg.hwnd)) {
                continue;
            }
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
        if (ng_windows_now() - start >= budget) break;
    }
    return TRUE;
}

/* The next vblank on the compositor's clock. Refresh rates only come as whole Hz, so a timer of
 * its own drifts against a 59.94 Hz display and drops a frame every so often. */
static BOOL ng_windows_next_vblank(LONGLONG now, LONGLONG* next) {
    typedef HRESULT (WINAPI *TimingFunc)(HWND, DWM_TIMING_INFO*);
    static TimingFunc timing = NULL;
    static BOOL looked = FALSE;
    if (!looked) {
        looked = TRUE;
        timing = (TimingFunc)ng_windows_api("dwmapi.dll", "DwmGetCompositionTimingInfo");
    }
    if (!timing) return FALSE;
    DWM_TIMING_INFO info;
    ZeroMemory(&info, sizeof(info));
    info.cbSize = sizeof(info);
    if (FAILED(timing(NULL, &info))) return FALSE;
    LONGLONG period = (LONGLONG)info.qpcRefreshPeriod;
    if (period <= 0) return FALSE;
    /* The compositor follows another monitor than the window's. */
    LONGLONG apart = period - g_frame_interval;
    if (apart < 0) apart = -apart;
    if (apart > period / 8) return FALSE;
    LONGLONG into = (now - (LONGLONG)info.qpcVBlank) % period;
    if (into < 0) into += period;
    LONGLONG wait = period - into;
    /* Fired just before a vblank: that one is this frame's. */
    if (wait < period / 2) wait += period;
    *next = now + wait;
    return TRUE;
}

static void ng_windows_run_frame(void) {
    if (g_in_frame) {
        g_frame_pending = TRUE;
        return;
    }
    LONGLONG now = ng_windows_now();
    if (!ng_windows_next_vblank(now, &g_next_frame)) {
        g_next_frame += g_frame_interval;
        if (g_next_frame <= now) g_next_frame = now + g_frame_interval;
    }
    g_in_frame = TRUE;
    ng_process_frames();
    ng_windows_present();
    g_in_frame = FALSE;
}

/* What a wait on the frame event and timer ended with: either one means a frame is wanted. */
static void ng_windows_frame_signal(DWORD result) {
    if (result == WAIT_OBJECT_0 + 1 && g_frame_timer) g_timer_armed = FALSE;
    if (result == WAIT_OBJECT_0 || (result == WAIT_OBJECT_0 + 1 && g_frame_timer)) {
        g_frame_pending = TRUE;
    }
}

/* Takes whatever frame requests and timer ticks came since the last look. */
static void ng_windows_take_frame_signals(void) {
    if (!g_frame_event) return;
    HANDLE handles[2] = { g_frame_event, g_frame_timer };
    DWORD count = g_frame_timer ? 2 : 1;
    /* both auto-reset, so this ends after each has been taken once */
    for (int i = 0; i < 2; i++) {
        DWORD result = WaitForMultipleObjects(count, handles, FALSE, 0);
        if (result != WAIT_OBJECT_0 && result != WAIT_OBJECT_0 + 1) return;
        ng_windows_frame_signal(result);
    }
}

/* Runs a wanted frame once its vblank is due, or sets the timer for then. */
static void ng_windows_serve_frame(void) {
    if (!g_frame_pending) return;
    LONGLONG now = ng_windows_now();
    if (now < g_next_frame && g_frame_timer) {
        if (g_timer_armed) return;
        LARGE_INTEGER due;
        due.QuadPart = -((g_next_frame - now) * 10000000 / g_qpc_freq);
        if (due.QuadPart == 0) due.QuadPart = -1;
        if (SetWaitableTimer(g_frame_timer, &due, 0, NULL, NULL, FALSE)) {
            g_timer_armed = TRUE;
            return;
        }
    }
    g_frame_pending = FALSE;
    ng_windows_run_frame();
}

void ng_windows_modal_begin(HWND hwnd) {
    SetTimer(hwnd, AUREA_FRAME_TIMER_ID, USER_TIMER_MINIMUM, NULL);
}

void ng_windows_modal_end(HWND hwnd) {
    KillTimer(hwnd, AUREA_FRAME_TIMER_ID);
}

/* Frames while a move, a resize or a menu runs its own message loop. */
void ng_windows_modal_tick(void) {
    ng_windows_take_frame_signals();
    ng_windows_serve_frame();
}

/* Fires only on the not-low to low edge. While memory stays low the query
 * keeps returning TRUE, so every later check returns FALSE and nothing repeats.
 * The state re-arms when the query reports not-low again. */
static BOOL ng_windows_memory_edge(BOOL prev_low, BOOL now_low) {
    return now_low && !prev_low;
}

static void ng_windows_check_memory(void) {
    if (!g_memory_notification) return;
    BOOL low = FALSE;
    if (!QueryMemoryResourceNotification(g_memory_notification, &low)) return;
    if (ng_windows_memory_edge(g_memory_low, low)) ng_windows_send_memory_warning();
    g_memory_low = low;
}

/* Auto-reset, and finer than a system tick where Windows has that. */
static HANDLE ng_windows_timer(void) {
    typedef HANDLE (WINAPI *TimerExFunc)(LPSECURITY_ATTRIBUTES, LPCWSTR, DWORD, DWORD);
    TimerExFunc timer_ex = (TimerExFunc)ng_windows_api("kernel32.dll", "CreateWaitableTimerExW");
    HANDLE timer = timer_ex ? timer_ex(NULL, NULL, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS) : NULL;
    return timer ? timer : CreateWaitableTimerW(NULL, FALSE, NULL);
}

static void ng_windows_loop_init(void) {
    if (g_frame_event) return;
    LARGE_INTEGER freq;
    QueryPerformanceFrequency(&freq);
    g_qpc_freq = freq.QuadPart;
    ng_windows_display_changed();
    g_next_frame = 0;
    g_timer_armed = FALSE;
    g_frame_pending = FALSE;

    g_frame_event = CreateEventA(NULL, FALSE, FALSE, NULL);
    g_frame_timer = ng_windows_timer();
    g_wait_timer = ng_windows_timer();
    g_memory_notification = CreateMemoryResourceNotification(LowMemoryResourceNotification);
    g_memory_low = FALSE;
    SetEvent(g_frame_event);
}

static void ng_windows_loop_cleanup(void) {
    if (g_memory_notification) {
        CloseHandle(g_memory_notification);
        g_memory_notification = NULL;
    }
    if (g_frame_timer) {
        CancelWaitableTimer(g_frame_timer);
        CloseHandle(g_frame_timer);
        g_frame_timer = NULL;
    }
    if (g_wait_timer) {
        CloseHandle(g_wait_timer);
        g_wait_timer = NULL;
    }
    if (g_frame_event) {
        CloseHandle(g_frame_event);
        g_frame_event = NULL;
    }
}

static BOOL g_settled = FALSE;

BOOL ng_windows_settled(void) {
    return g_settled;
}

/* After the loop's first turn: what windows put off so the first frame comes sooner. */
static void ng_windows_settle(void) {
    if (g_settled) return;
    g_settled = TRUE;
    ng_windows_drops_settle();
    ng_windows_wintab_sync();
}

/* Waits up to that many microseconds; negative waits without a limit. */
static BOOL ng_windows_turn(long long timeout_us) {
    HANDLE handles[3] = { g_frame_event, g_frame_timer };
    DWORD count = g_frame_timer ? 2 : 1;
    DWORD timeout_ms = INFINITE;
    BOOL timed = FALSE;
    if (timeout_us == 0) {
        timeout_ms = 0;
    } else if (timeout_us > 0) {
        /* the wait's own timeout takes whole milliseconds and ends on a system tick */
        LARGE_INTEGER due;
        due.QuadPart = timeout_us > LLONG_MAX / 10 ? -LLONG_MAX : -timeout_us * 10;
        timed = g_wait_timer && SetWaitableTimer(g_wait_timer, &due, 0, NULL, NULL, FALSE);
        if (timed) {
            handles[count++] = g_wait_timer;
        } else {
            timeout_ms = timeout_us / 1000 >= INFINITE - 1 ? INFINITE - 1 : (DWORD)(timeout_us / 1000 + 1);
        }
    }
    DWORD result = MsgWaitForMultipleObjectsEx(
        count, handles,
        timeout_ms,
        QS_ALLINPUT,
        MWMO_ALERTABLE | MWMO_INPUTAVAILABLE);

    if (result == WAIT_TIMEOUT || (timed && result == WAIT_OBJECT_0 + count - 1)) return TRUE;
    /* past the handles and the message queue: a failed wait */
    if (result > WAIT_OBJECT_0 + count && result != WAIT_IO_COMPLETION) return FALSE;
    /* the wait took the auto-reset handle it ended on */
    ng_windows_frame_signal(result);

    if (!ng_windows_drain_messages()) return FALSE;
    ng_windows_check_memory();
    ng_windows_take_frame_signals();
    ng_windows_serve_frame();
    ng_windows_settle();
    return TRUE;
}

int ng_windows_run(void) {
    ng_windows_loop_init();
    while (ng_windows_turn(-1)) {
    }
    ng_windows_loop_cleanup();
    return NG_SUCCESS;
}

int ng_windows_wait_events(long long timeout_us) {
    ng_windows_loop_init();
    ng_windows_turn(timeout_us);
    return NG_SUCCESS;
}

int ng_windows_poll_events(void) {
    ng_windows_drain_messages();
    ng_windows_settle();
    return NG_SUCCESS;
}
