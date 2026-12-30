#include "linux.h"
#include "linux/utils.h"
#include "linux/window.h"
#include "linux/menu.h"
#include "linux/elements.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"
#include <glib-unix.h>
#include <gtk/gtk.h>
#include <sys/timerfd.h>
#include <unistd.h>

static guint g_frame_source_id = 0;
static gint64 g_next_frame_us = 0;
static gint64 g_frame_interval_us = 16667;

// A hidden window's frame clock can stop; animations still run this slowly.
#define NG_LINUX_CLOCK_WAIT_MS 100

static void ng_linux_update_frame_interval(void) {
    GdkDisplay* display = gdk_display_get_default();
    int best_mhz = 0;
    if (display) {
        int count = gdk_display_get_n_monitors(display);
        for (int i = 0; i < count; i++) {
            GdkMonitor* monitor = gdk_display_get_monitor(display, i);
            int mhz = monitor ? gdk_monitor_get_refresh_rate(monitor) : 0;
            if (mhz > best_mhz) best_mhz = mhz;
        }
    }
    if (best_mhz <= 0) best_mhz = 60000;
    g_frame_interval_us = (gint64)1000000000 / best_mhz;
}

static gboolean process_frames_once(gpointer user_data) {
    (void)user_data;
    g_frame_source_id = 0;
    ng_linux_update_frame_interval();
    gint64 now = g_get_monotonic_time();
    g_next_frame_us += g_frame_interval_us;
    if (g_next_frame_us <= now) g_next_frame_us = now + g_frame_interval_us;
    ng_process_frames();
    return G_SOURCE_REMOVE;
}

// Update comes before paint, so what a frame draws reaches the screen on this beat.
static void ng_linux_frame_clock_update(GdkFrameClock* clock, gpointer user_data) {
    (void)clock;
    (void)user_data;
    if (g_frame_source_id == 0) return;
    g_source_remove(g_frame_source_id);
    g_frame_source_id = 0;
    ng_process_frames();
}

// Asks the frame clock of every window on screen, the fastest monitor's firing first.
static gboolean ng_linux_request_clocks(void) {
    gboolean requested = FALSE;
    GList* windows = gtk_window_list_toplevels();
    for (GList* item = windows; item != NULL; item = item->next) {
        GtkWidget* widget = GTK_WIDGET(item->data);
        if (!gtk_widget_get_mapped(widget)) continue;
        GdkWindow* window = gtk_widget_get_window(widget);
        GdkFrameClock* clock = window ? gdk_window_get_frame_clock(window) : NULL;
        if (!clock) continue;
        if (!g_object_get_data(G_OBJECT(clock), "aurea-frames")) {
            g_object_set_data(G_OBJECT(clock), "aurea-frames", clock);
            g_signal_connect(clock, "update", G_CALLBACK(ng_linux_frame_clock_update), NULL);
        }
        gdk_frame_clock_request_phase(clock, GDK_FRAME_CLOCK_PHASE_UPDATE);
        requested = TRUE;
    }
    g_list_free(windows);
    return requested;
}

int ng_linux_run(void) {
    gtk_main();
    return NG_SUCCESS;
}

int ng_linux_poll_events(void) {
    int iterations = 0;
    while (iterations < 64 && g_main_context_iteration(NULL, FALSE)) {
        iterations++;
    }
    return NG_SUCCESS;
}

static gboolean ng_linux_wait_timed_out(gint fd, GIOCondition condition, gpointer user_data) {
    (void)condition;
    (void)user_data;
    guint64 times;
    ssize_t got = read(fd, &times, sizeof times);
    (void)got;
    return G_SOURCE_CONTINUE;
}

/* Sets the timer that ends a wait; 0 stops it. GLib's own timers wake on whole milliseconds. It
 * stays for good: a source taken off GLib's loop ends the next wait at once. */
static void ng_linux_wait_timer(long long timeout_us) {
    static int timer = -1;
    if (timer < 0) {
        timer = timerfd_create(CLOCK_MONOTONIC, TFD_CLOEXEC | TFD_NONBLOCK);
        if (timer < 0) return;
        g_unix_fd_add(timer, G_IO_IN, ng_linux_wait_timed_out, NULL);
    }
    struct itimerspec at = {0};
    at.it_value.tv_sec = (time_t)(timeout_us / 1000000);
    at.it_value.tv_nsec = (long)(timeout_us % 1000000) * 1000;
    timerfd_settime(timer, 0, &at, NULL);
}

int ng_linux_wait_events(long long timeout_us) {
    if (timeout_us == 0) return ng_linux_poll_events();
    if (timeout_us > 0) ng_linux_wait_timer(timeout_us);
    g_main_context_iteration(NULL, TRUE);
    ng_linux_poll_events();
    if (timeout_us > 0) ng_linux_wait_timer(0);
    return NG_SUCCESS;
}

static gint g_request_posted = 0;

static gboolean ng_linux_schedule_frame(gpointer user_data) {
    (void)user_data;
    g_atomic_int_set(&g_request_posted, 0);
    if (g_frame_source_id != 0) return G_SOURCE_REMOVE;
    guint delay_ms;
    if (ng_linux_request_clocks()) {
        delay_ms = NG_LINUX_CLOCK_WAIT_MS;
    } else {
        gint64 wait_us = g_next_frame_us - g_get_monotonic_time();
        delay_ms = wait_us > 0 ? (guint)((wait_us + 999) / 1000) : 0;
    }
    g_frame_source_id = g_timeout_add_full(G_PRIORITY_DEFAULT, delay_ms,
        process_frames_once, NULL, NULL);
    return G_SOURCE_REMOVE;
}

void ng_linux_request_frame(void) {
    if (g_atomic_int_compare_and_exchange(&g_request_posted, 0, 1)) {
        g_main_context_invoke(NULL, ng_linux_schedule_frame, NULL);
    }
}
