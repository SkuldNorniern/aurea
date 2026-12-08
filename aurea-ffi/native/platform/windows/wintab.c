#include "pen.h"
#include "window.h"
#include "utils.h"
#include "window_state.h"
#include "common/rust_callbacks.h"
#include "elements/common.h"

#include <math.h>

/* wintab.h is not in the Windows SDK and the driver ships the dll, so only what is used is here. */

#define WT_DEFBASE 0x7FF0
#define WT_PACKET (WT_DEFBASE + 0)
#define WT_CTXOVERLAP (WT_DEFBASE + 1)
#define WT_PROXIMITY (WT_DEFBASE + 5)

#define CXS_ONTOP 0x0004

#define WTI_DEFSYSCTX 4
#define WTI_DEVICES 100
#define DVC_NPRESSURE 15
#define DVC_ORIENTATION 17

#define CXO_MESSAGES 0x0004

#define PK_STATUS 0x0002
#define PK_TIME 0x0004
#define PK_CURSOR 0x0020
#define PK_BUTTONS 0x0040
#define PK_X 0x0080
#define PK_Y 0x0100
#define PK_NORMAL_PRESSURE 0x0400
#define PK_ORIENTATION 0x1000
#define AUREA_WT_PACKET_DATA \
    (PK_STATUS | PK_TIME | PK_CURSOR | PK_BUTTONS | PK_X | PK_Y | PK_NORMAL_PRESSURE | PK_ORIENTATION)

#define TPS_PROXIMITY 0x0001
#define TPS_INVERT 0x0010

#define AUREA_WT_QUEUE 128
#define AUREA_WT_QUEUE_LEAST 16
#define AUREA_WT_NAME 40
#define AUREA_WT_PI 3.14159265358979323846

typedef DWORD WTPKT;
typedef DWORD FIX32;
typedef void* HCTX;

typedef struct {
    WCHAR lcName[AUREA_WT_NAME];
    UINT lcOptions;
    UINT lcStatus;
    UINT lcLocks;
    UINT lcMsgBase;
    UINT lcDevice;
    UINT lcPktRate;
    WTPKT lcPktData;
    WTPKT lcPktMode;
    WTPKT lcMoveMask;
    DWORD lcBtnDnMask;
    DWORD lcBtnUpMask;
    LONG lcInOrgX, lcInOrgY, lcInOrgZ;
    LONG lcInExtX, lcInExtY, lcInExtZ;
    LONG lcOutOrgX, lcOutOrgY, lcOutOrgZ;
    LONG lcOutExtX, lcOutExtY, lcOutExtZ;
    FIX32 lcSensX, lcSensY, lcSensZ;
    BOOL lcSysMode;
    int lcSysOrgX, lcSysOrgY;
    int lcSysExtX, lcSysExtY;
    FIX32 lcSysSensX, lcSysSensY;
} WtContext;

typedef struct {
    LONG axMin;
    LONG axMax;
    UINT axUnits;
    FIX32 axResolution;
} WtAxis;

/* Fields in the order of their PK_ bits, as AUREA_WT_PACKET_DATA asks. */
typedef struct {
    UINT status;
    DWORD time;
    UINT cursor;
    DWORD buttons;
    LONG x;
    LONG y;
    UINT pressure;
    int azimuth;
    int altitude;
    int twist;
} WtPacket;

typedef UINT (WINAPI *WtInfoFunc)(UINT, UINT, LPVOID);
typedef HCTX (WINAPI *WtOpenFunc)(HWND, WtContext*, BOOL);
typedef BOOL (WINAPI *WtCloseFunc)(HCTX);
typedef int (WINAPI *WtPacketsGetFunc)(HCTX, int, LPVOID);
typedef BOOL (WINAPI *WtQueueSizeSetFunc)(HCTX, int);
typedef BOOL (WINAPI *WtOverlapFunc)(HCTX, BOOL);

static struct {
    int looked_up;
    WtInfoFunc info;
    WtOpenFunc open;
    WtCloseFunc close;
    WtPacketsGetFunc packets_get;
    WtQueueSizeSetFunc queue_size_set;
    WtOverlapFunc overlap;
} g_wt_api;

/* What the status reports as the last failure. */
enum { AUREA_WT_OK, AUREA_WT_UNAVAILABLE, AUREA_WT_OPEN_FAILED, AUREA_WT_NO_PRESSURE };
#define AUREA_WT_RETRY_MS 500
#define AUREA_WT_RETRIES 8
#define AUREA_WT_RECENT_MS 1000

static struct {
    /* The app's foreground window, if any. */
    HWND active_root;
    /* The window that should hold the context, and the one that does. */
    HWND host;
    HWND owner;
    /* The window a stroke in progress belongs to. */
    HWND target;
    HCTX context;
    int error;
    int logged;
    int attempts;
    DWORD last_try;
    DWORD last_packet;
    int has_packet;
    WtContext shape;
    WtAxis pressure;
    WtAxis orientation[3];
    int contact;
    int skip;
    unsigned int flags;
    double last_x;
    double last_y;
} g_wt;

/* Not the current folder: only the driver's dll, or the app's own beside it. Those flags need
   Windows 8 or KB2533623; without them, the system folder by full path. */
static HMODULE ng_windows_wintab_load(void) {
    HMODULE dll = LoadLibraryExW(L"wintab32.dll", NULL,
                                 LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (dll || GetLastError() != ERROR_INVALID_PARAMETER) return dll;
    const wchar_t name[] = L"\\wintab32.dll";
    WCHAR path[MAX_PATH];
    UINT room = MAX_PATH - (UINT)(sizeof(name) / sizeof(name[0]));
    UINT len = GetSystemDirectoryW(path, room);
    if (len == 0 || len >= room) return NULL;
    wcscpy_s(path + len, MAX_PATH - len, name);
    return LoadLibraryW(path);
}

static int ng_windows_wintab_api(void) {
    if (!g_wt_api.looked_up) {
        g_wt_api.looked_up = 1;
        HMODULE dll = ng_windows_wintab_load();
        if (dll) {
            g_wt_api.info = (WtInfoFunc)GetProcAddress(dll, "WTInfoW");
            g_wt_api.open = (WtOpenFunc)GetProcAddress(dll, "WTOpenW");
            g_wt_api.close = (WtCloseFunc)GetProcAddress(dll, "WTClose");
            g_wt_api.packets_get = (WtPacketsGetFunc)GetProcAddress(dll, "WTPacketsGet");
            g_wt_api.queue_size_set = (WtQueueSizeSetFunc)GetProcAddress(dll, "WTQueueSizeSet");
            g_wt_api.overlap = (WtOverlapFunc)GetProcAddress(dll, "WTOverlap");
        }
    }
    return g_wt_api.info && g_wt_api.open && g_wt_api.close && g_wt_api.packets_get && g_wt_api.queue_size_set;
}

/* Reports the stroke as dropped, once. */
void ng_windows_wintab_yield(void) {
    if (!g_wt.contact || !g_wt.target) {
        g_wt.contact = 0;
        return;
    }
    g_wt.contact = 0;
    ng_invoke_pen((void*)g_wt.target, g_wt.last_x, g_wt.last_y, 0.0f, 0.0f, 0.0f, 0.0f, AUREA_PEN_CANCEL, g_wt.flags,
                  ng_windows_modifiers(), 0.0);
}

static void ng_windows_wintab_close(void) {
    ng_windows_wintab_yield();
    if (g_wt.context) g_wt_api.close(g_wt.context);
    g_wt.context = NULL;
    g_wt.owner = NULL;
    g_wt.target = NULL;
    g_wt.skip = 0;
    g_wt.has_packet = 0;
}

/* Each kind of failure is logged once. */
static void ng_windows_wintab_fail(int error, const char* what) {
    g_wt.error = error;
    if (what && !(g_wt.logged & (1 << error))) {
        g_wt.logged |= 1 << error;
        LOG_WARN("wintab: %s", what);
    }
}

/* A driver can hang in WTOpen for good (a Huion one did), and the window would never draw. So the
   first open is tried on a thread of its own, the window waits for it a short while, and a driver
   that has not answered is not called from the window. */
enum { AUREA_WT_PROBE_NONE, AUREA_WT_PROBE_RUNNING, AUREA_WT_PROBE_OK, AUREA_WT_PROBE_FAILED };
#define AUREA_WT_PROBE_MS 300
static volatile LONG g_wt_probe = AUREA_WT_PROBE_NONE;

static DWORD WINAPI ng_windows_wintab_probe(LPVOID done) {
    int ok = 0;
    HWND hwnd = CreateWindowExW(0, L"STATIC", NULL, 0, 0, 0, 0, 0, HWND_MESSAGE, NULL, NULL, NULL);
    WtContext lc;
    ZeroMemory(&lc, sizeof(lc));
    if (hwnd && g_wt_api.info(WTI_DEFSYSCTX, 0, &lc) != 0) {
        HCTX context = g_wt_api.open(hwnd, &lc, FALSE);
        if (context) g_wt_api.close(context);
        ok = context != NULL;
    }
    if (hwnd) DestroyWindow(hwnd);
    InterlockedExchange(&g_wt_probe, ok ? AUREA_WT_PROBE_OK : AUREA_WT_PROBE_FAILED);
    SetEvent((HANDLE)done);
    return 0;
}

/* Whether the driver opened a context on the probe thread. A probe still running is a driver that
   hangs: its thread and event are left to it. */
static int ng_windows_wintab_answers(void) {
    LONG state = InterlockedCompareExchange(&g_wt_probe, AUREA_WT_PROBE_RUNNING, AUREA_WT_PROBE_NONE);
    if (state == AUREA_WT_PROBE_NONE) {
        HANDLE done = CreateEventA(NULL, TRUE, FALSE, NULL);
        HANDLE thread = done ? CreateThread(NULL, 0, ng_windows_wintab_probe, done, 0, NULL) : NULL;
        if (!thread) {
            if (done) CloseHandle(done);
            InterlockedExchange(&g_wt_probe, AUREA_WT_PROBE_FAILED);
            return 0;
        }
        CloseHandle(thread);
        if (WaitForMultipleObjects(1, &done, FALSE, AUREA_WT_PROBE_MS) == WAIT_OBJECT_0) CloseHandle(done);
    }
    return g_wt_probe == AUREA_WT_PROBE_OK;
}

static void ng_windows_wintab_open(HWND root) {
    g_wt.attempts++;
    g_wt.last_try = GetTickCount();
    if (!ng_windows_wintab_api() || g_wt_api.info(0, 0, NULL) == 0) {
        /* No driver is normal, and nothing to retry. */
        g_wt.error = AUREA_WT_UNAVAILABLE;
        g_wt.attempts = AUREA_WT_RETRIES;
        return;
    }
    /* A probe that opened nothing may do better next time; one still running is a hung driver. */
    InterlockedCompareExchange(&g_wt_probe, AUREA_WT_PROBE_NONE, AUREA_WT_PROBE_FAILED);
    WtContext lc;
    ZeroMemory(&lc, sizeof(lc));
    if (!ng_windows_wintab_answers() || g_wt_api.info(WTI_DEFSYSCTX, 0, &lc) == 0) {
        ng_windows_wintab_fail(AUREA_WT_OPEN_FAILED, "the driver gave no context");
        return;
    }
    lc.lcOptions |= CXO_MESSAGES;
    lc.lcMsgBase = WT_DEFBASE;
    lc.lcPktData = AUREA_WT_PACKET_DATA;
    lc.lcPktMode = 0;
    lc.lcMoveMask = AUREA_WT_PACKET_DATA;
    lc.lcBtnDnMask = 0xFFFFFFFF;
    lc.lcBtnUpMask = 0xFFFFFFFF;
    /* All the tablet's resolution, top to bottom; mapped to the screen here, keeping fractions. */
    lc.lcOutOrgX = 0;
    lc.lcOutOrgY = 0;
    lc.lcOutExtX = lc.lcInExtX;
    lc.lcOutExtY = -lc.lcInExtY;

    HCTX context = g_wt_api.open(root, &lc, TRUE);
    if (!context) {
        ng_windows_wintab_fail(AUREA_WT_OPEN_FAILED, "WTOpen failed");
        return;
    }
    /* The device the context reads, not always the first. */
    UINT device = WTI_DEVICES + lc.lcDevice;
    WtAxis pressure, orientation[3];
    ZeroMemory(&pressure, sizeof(pressure));
    ZeroMemory(orientation, sizeof(orientation));
    if (g_wt_api.info(device, DVC_NPRESSURE, &pressure) == 0 || ng_windows_wintab_axis(pressure.axMin, pressure.axMax, 0) < 0.0f) {
        /* Reading every touch as full pressure is worse than no wintab: Ink or the mouse stays. */
        g_wt_api.close(context);
        ng_windows_wintab_fail(AUREA_WT_NO_PRESSURE, "the tablet has no pressure axis, not used");
        g_wt.attempts = AUREA_WT_RETRIES;
        return;
    }
    if (g_wt_api.info(device, DVC_ORIENTATION, orientation) == 0) ZeroMemory(orientation, sizeof(orientation));
    for (int size = AUREA_WT_QUEUE; size >= AUREA_WT_QUEUE_LEAST; size /= 2) {
        if (g_wt_api.queue_size_set(context, size)) break;
    }
    if (g_wt_api.overlap) g_wt_api.overlap(context, TRUE);
    g_wt.pressure = pressure;
    memcpy(g_wt.orientation, orientation, sizeof(orientation));
    g_wt.context = context;
    g_wt.owner = root;
    g_wt.shape = lc;
    g_wt.error = AUREA_WT_OK;
    g_wt.logged = 0;
}

/* Another window of the app to hold the context, other than `skip`. */
static HWND ng_windows_wintab_pick(HWND skip) {
    for (NGWindow* w = ng_windows_windows(); w; w = w->next) {
        if (w->hwnd != skip) return w->hwnd;
    }
    return NULL;
}

/* One context for the whole app, held by one window and open while the app is in the background,
   so the press that activates a window already has its packets. Packets go to the window under
   the pen. The context opens once the first frame is out: the driver takes a while to answer. */
void ng_windows_wintab_sync(void) {
    if (!ng_windows_settled()) return;
    if (!g_wt.host) g_wt.host = ng_windows_wintab_pick(NULL);
    HWND want = ng_windows_pen_mode() == AUREA_PEN_MODE_SYSTEM ? NULL : g_wt.host;
    if (g_wt.owner == want) return;
    ng_windows_wintab_close();
    if (want) ng_windows_wintab_open(want);
}

void ng_windows_wintab_activate(HWND root, int active) {
    if (active) {
        g_wt.active_root = root;
        if (!g_wt.context) g_wt.attempts = 0;
    } else if (g_wt.active_root == root) {
        g_wt.active_root = NULL;
    }
    ng_windows_wintab_sync();
    /* The app's context goes above another app's. */
    if (active && g_wt.context && g_wt_api.overlap) g_wt_api.overlap(g_wt.context, TRUE);
}

void ng_windows_wintab_destroyed(HWND root) {
    if (g_wt.active_root == root) g_wt.active_root = NULL;
    if (g_wt.target == root) {
        g_wt.contact = 0;
        g_wt.target = NULL;
    }
    if (g_wt.host == root) {
        ng_windows_wintab_close();
        g_wt.host = ng_windows_wintab_pick(root);
        g_wt.attempts = 0;
        ng_windows_wintab_sync();
    }
}

unsigned int ng_windows_wintab_status(void) {
    unsigned int bits = (unsigned int)g_wt.error << 8;
    if (g_wt.context) bits |= 1u;
    if (ng_windows_wintab_recent()) bits |= 2u;
    return bits;
}

/* Packets came lately, so wintab is the one sending the pen. */
int ng_windows_wintab_recent(void) {
    return g_wt.context && g_wt.has_packet && GetTickCount() - g_wt.last_packet < AUREA_WT_RECENT_MS;
}

static double ng_windows_wintab_fraction(LONG value, LONG extent) {
    long long span = extent < 0 ? -(long long)extent : (long long)extent;
    return span > 0 ? (double)value / (double)span : 0.0;
}

/* A value in an axis's range as 0 to 1; negative for an axis with no range, which reads nothing. */
float ng_windows_wintab_axis(LONG min, LONG max, LONG value) {
    if (max <= min) return -1.0f;
    float at = (float)(value - min) / (float)(max - min);
    return at < 0.0f ? 0.0f : at > 1.0f ? 1.0f : at;
}

/* The open checked the axis, so there is a range. */
static float ng_windows_wintab_pressure(const WtPacket* packet) {
    float value = ng_windows_wintab_axis(g_wt.pressure.axMin, g_wt.pressure.axMax, (LONG)packet->pressure);
    return value < 0.0f ? 0.0f : value;
}

/* Azimuth is clockwise from up and altitude up from the tablet; a pen lying towards the right or
   the user tilts positive, as with Windows Ink. */
static void ng_windows_wintab_tilt(const WtPacket* packet, float* tilt_x, float* tilt_y) {
    *tilt_x = 0.0f;
    *tilt_y = 0.0f;
    LONG full_turn = g_wt.orientation[0].axMax;
    LONG upright = g_wt.orientation[1].axMax;
    if (full_turn <= 0 || upright <= 0) return;
    double altitude = fabs((double)packet->altitude) / (double)upright * (AUREA_WT_PI / 2.0);
    double azimuth = (double)packet->azimuth / (double)full_turn * (2.0 * AUREA_WT_PI);
    double x = cos(altitude) * sin(azimuth);
    double y = -cos(altitude) * cos(azimuth);
    double z = sin(altitude);
    *tilt_x = (float)(atan2(x, z) * 180.0 / AUREA_WT_PI);
    *tilt_y = (float)(atan2(y, z) * 180.0 / AUREA_WT_PI);
}

static float ng_windows_wintab_twist(const WtPacket* packet) {
    LONG full_turn = g_wt.orientation[2].axMax;
    return full_turn > 0 ? (float)packet->twist * 360.0f / (float)full_turn : 0.0f;
}

static double ng_windows_wintab_age(const WtPacket* packet) {
    DWORD ms = GetTickCount() - packet->time;
    return ms < 1000 ? (double)ms / 1000.0 : 0.0;
}

/* The window of the app under a screen point, if one is. */
static HWND ng_windows_wintab_window_at(double sx, double sy) {
    POINT at = {(LONG)sx, (LONG)sy};
    HWND under = WindowFromPoint(at);
    HWND root = under ? GetAncestor(under, GA_ROOT) : NULL;
    if (!root || GetWindowThreadProcessId(root, NULL) != GetCurrentThreadId()) return NULL;
    return ng_windows_window_state(root) ? root : NULL;
}

static void ng_windows_wintab_packet(const WtPacket* packet) {
    float pressure = ng_windows_wintab_pressure(packet);
    int in_range = !(packet->status & TPS_PROXIMITY);
    int contact = in_range && ((packet->buttons & 1u) || pressure > 0.0f);
    const WtContext* lc = &g_wt.shape;
    double sx = lc->lcSysOrgX + ng_windows_wintab_fraction(packet->x, lc->lcOutExtX) * lc->lcSysExtX;
    double sy = lc->lcSysOrgY + ng_windows_wintab_fraction(packet->y, lc->lcOutExtY) * lc->lcSysExtY;

    /* A stroke started outside belongs to whatever is there, and one started in a window stays there. */
    if (g_wt.skip) {
        if (contact) return;
        g_wt.skip = 0;
    }
    HWND root = g_wt.contact ? g_wt.target : ng_windows_wintab_window_at(sx, sy);
    if (!root) {
        g_wt.skip = contact;
        return;
    }

    POINT origin = {0, 0};
    ClientToScreen(root, &origin);
    float scale = ng_windows_get_scale_factor((NGHandle)root);
    double logical = scale > 1.0f ? (double)scale : 1.0;
    unsigned int phase = contact ? (g_wt.contact ? AUREA_PEN_MOVE : AUREA_PEN_DOWN)
                                 : (g_wt.contact ? AUREA_PEN_UP : AUREA_PEN_HOVER);
    float tilt_x, tilt_y;
    ng_windows_wintab_tilt(packet, &tilt_x, &tilt_y);
    unsigned int flags = AUREA_PEN_WINTAB;
    if (packet->status & TPS_INVERT) flags |= AUREA_PEN_ERASER;
    if (packet->buttons & ~1u) flags |= AUREA_PEN_BARREL;

    g_wt.contact = contact;
    g_wt.target = root;
    g_wt.flags = flags;
    g_wt.last_x = (sx - origin.x) / logical;
    g_wt.last_y = (sy - origin.y) / logical;
    ng_invoke_pen((void*)root, g_wt.last_x, g_wt.last_y, pressure, tilt_x, tilt_y, ng_windows_wintab_twist(packet),
                  phase, flags, ng_windows_modifiers(), ng_windows_wintab_age(packet));
}

static void ng_windows_wintab_drain(void) {
    WtPacket packets[AUREA_WT_QUEUE];
    int count = g_wt_api.packets_get(g_wt.context, AUREA_WT_QUEUE, packets);
    if (count <= 0) return;
    g_wt.has_packet = 1;
    g_wt.last_packet = GetTickCount();
    if (ng_windows_pen_ink_live()) return;
    for (int i = 0; i < count; i++) {
        ng_windows_wintab_packet(&packets[i]);
    }
}

/* A message that says the pen is about, so a context that failed to open is tried again. */
static int ng_windows_wintab_pen_about(UINT msg) {
    return msg == WM_POINTERENTER || msg == WM_POINTERDOWN || msg == WM_POINTERUPDATE || msg == WM_MOUSEMOVE ||
           msg == WM_LBUTTONDOWN;
}

void ng_windows_wintab_message(HWND root, UINT msg, WPARAM wParam, LPARAM lParam) {
    if (!g_wt.context) {
        int wanted = ng_windows_pen_mode() != AUREA_PEN_MODE_SYSTEM;
        int retry = g_wt.host && g_wt.error == AUREA_WT_OPEN_FAILED && g_wt.attempts < AUREA_WT_RETRIES &&
                    ng_windows_wintab_pen_about(msg) && GetTickCount() - g_wt.last_try >= AUREA_WT_RETRY_MS;
        /* A window made after the last was gone has no host yet. */
        if (wanted && (retry || (!g_wt.host && msg == WM_SHOWWINDOW))) ng_windows_wintab_sync();
        return;
    }
    if (root != g_wt.owner) return;
    if (msg == WT_PACKET) {
        ng_windows_wintab_drain();
    } else if (msg == WT_CTXOVERLAP && (HCTX)wParam == g_wt.context) {
        /* Another app's context went on top while this one is in front. */
        if (g_wt.active_root && !(lParam & CXS_ONTOP) && g_wt_api.overlap) g_wt_api.overlap(g_wt.context, TRUE);
    } else if (msg == WT_PROXIMITY && LOWORD(lParam) == 0 && g_wt.contact && g_wt.target) {
        /* Out of range with no packet saying the tip lifted. */
        g_wt.contact = 0;
        ng_invoke_pen((void*)g_wt.target, g_wt.last_x, g_wt.last_y, 0.0f, 0.0f, 0.0f, 0.0f, AUREA_PEN_UP, g_wt.flags,
                      ng_windows_modifiers(), 0.0);
    }
}
