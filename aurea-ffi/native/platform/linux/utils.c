#include "utils.h"
#include "keyboard.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"
#include "window.h"
#include "window_state.h"
#include <dlfcn.h>
#include <errno.h>
#include <fontconfig/fontconfig.h>
#include <glib-unix.h>
#include <gtk/gtk.h>
#include <pango/pangofc-fontmap.h>
#include <signal.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>

static gboolean gtk_initialized = FALSE;
static void ng_linux_watch_theme(void);

/* SIGTERM and SIGHUP, which systemd also sends at log-out and shutdown, reach the quit hook on the
   UI thread as a session end. With no hook each window is asked, as its close button asks, hidden
   ones too: a close guard holds its window, and hide-on-close does not hold a session end. */
static gboolean ng_linux_quit_signal(gpointer data) {
    (void)data;
    if (ng_invoke_quit_request(4) != -1) return G_SOURCE_CONTINUE;
    /* the list holds no references and a close may drop any window */
    GList* windows = gtk_window_list_toplevels();
    for (GList* at = windows; at; at = at->next) g_object_ref(at->data);
    for (GList* at = windows; at; at = at->next) {
        GtkWindow* window = GTK_WINDOW(at->data);
        if (gtk_window_get_window_type(window) != GTK_WINDOW_TOPLEVEL) continue;
        NgLinuxWindow* state = ng_linux_window_find(GTK_WIDGET(window));
        if (state) state->hide_on_close = FALSE;
        /* gtk_window_close is dropped for a window a modal sheet blocks, which would keep the app up */
        ng_linux_window_request_close((NGHandle)window);
    }
    g_list_free_full(windows, g_object_unref);
    return G_SOURCE_CONTINUE;
}

/* Once per process: GTK is set up again for each first window, the handlers must not add up.
   A SIGHUP ignored at start, as nohup leaves it, stays ignored. */
static void ng_linux_watch_signals(void) {
    static gboolean watched = FALSE;
    if (watched) return;
    watched = TRUE;
    g_unix_signal_add(SIGTERM, ng_linux_quit_signal, NULL);
    struct sigaction inherited;
    if (sigaction(SIGHUP, NULL, &inherited) == 0 && inherited.sa_handler == SIG_IGN) return;
    g_unix_signal_add(SIGHUP, ng_linux_quit_signal, NULL);
}

/* GMemoryMonitor is GLib 2.64, above the 2.56 floor, so it is looked up at run time. */
typedef GObject* (*MemoryMonitorDup)(void);
/* G_MEMORY_MONITOR_WARNING_LEVEL_LOW */
#define MEMORY_LEVEL_LOW 50
static GObject* memory_monitor = NULL;
static gulong memory_handler = 0;
static gint64 last_memory_warning = 0;

/* There is no signal for the pressure easing, so warnings within 10 s of the last are dropped.
   Lifecycle code 8 is MemoryWarning in the Rust event_from_id table. */
static void ng_linux_memory_warning(GObject* monitor, int level, gpointer data) {
    (void)monitor;
    (void)data;
    gint64 now = g_get_monotonic_time();
    if (level < MEMORY_LEVEL_LOW) return;
    if (last_memory_warning && now - last_memory_warning < 10 * G_USEC_PER_SEC) return;
    last_memory_warning = now;
    /* the list holds no references and a callback may drop any window, so hold them all */
    GList* windows = gtk_window_list_toplevels();
    for (GList* at = windows; at; at = at->next) g_object_ref(at->data);
    for (GList* at = windows; at; at = at->next) {
        GtkWidget* window = GTK_WIDGET(at->data);
        NgLinuxWindow* state = ng_linux_window_find(window);
        if (state && state->lifecycle) ng_invoke_lifecycle_callback((void*)window, 8);
    }
    g_list_free_full(windows, g_object_unref);
}

static void ng_linux_watch_memory(void) {
    void* self = dlopen(NULL, RTLD_LAZY);
    if (!self) return;
    MemoryMonitorDup dup = (MemoryMonitorDup)dlsym(self, "g_memory_monitor_dup_default");
    dlclose(self);
    if (!dup) return;
    memory_monitor = dup();
    if (memory_monitor) {
        memory_handler = g_signal_connect(memory_monitor, "low-memory-warning",
                                          G_CALLBACK(ng_linux_memory_warning), NULL);
    }
}

/* The app's font as a style sheet on the screen, so widgets and menus made before it change too.
   NULL while the system's font is wanted. Kept until GTK is up, then put on by init. */
static gchar* g_native_css = NULL;
static GtkCssProvider* g_native_provider = NULL;

/* A CSS number for a weight: GTK3 takes the hundreds. */
static int ng_linux_css_weight(int weight) {
    int hundreds = (weight + 50) / 100;
    return (hundreds < 1 ? 1 : hundreds > 9 ? 9 : hundreds) * 100;
}

static gchar* ng_linux_native_font_css(const char* family, float size, int weight, int italic) {
    GString* css = g_string_new("window, window *, menubar, menubar *, menu, menu *, tooltip *\n{\n");
    if (family[0]) {
        g_string_append(css, "  font-family: \"");
        for (const char* at = family; *at; at++) {
            if ((unsigned char)*at < 0x20) continue;
            if (*at == '"' || *at == '\\') g_string_append_c(css, '\\');
            g_string_append_c(css, *at);
        }
        g_string_append(css, "\";\n");
    }
    if (size > 0.0f) g_string_append_printf(css, "  font-size: %dpx;\n", (int)(size + 0.5f));
    g_string_append_printf(css, "  font-weight: %d;\n  font-style: %s;\n}\n",
                           ng_linux_css_weight(weight), italic ? "italic" : "normal");
    /* the rule above outranks the theme's own for fixed-width widgets: they keep their face */
    if (family[0]) g_string_append(css, "window .monospace, window .monospace *\n{\n  font-family: monospace;\n}\n");
    return g_string_free(css, FALSE);
}

void ng_linux_apply_native_font(void) {
    GdkScreen* screen = gdk_screen_get_default();
    if (!screen) return;
    if (g_native_provider) {
        gtk_style_context_remove_provider_for_screen(screen, GTK_STYLE_PROVIDER(g_native_provider));
        g_clear_object(&g_native_provider);
    }
    if (!g_native_css) return;
    GtkCssProvider* provider = gtk_css_provider_new();
    if (!gtk_css_provider_load_from_data(provider, g_native_css, -1, NULL)) {
        g_object_unref(provider);
        return;
    }
    gtk_style_context_add_provider_for_screen(screen, GTK_STYLE_PROVIDER(provider),
                                              GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
    g_native_provider = provider;
}

/* Fontconfig takes only files, so the font goes to one in memory. It stays open, as fontconfig and
   Pango open it by its path. */
int ng_linux_add_native_font(const unsigned char* data, size_t len) {
    int fd = (int)syscall(SYS_memfd_create, "aurea-font", 1u /* MFD_CLOEXEC */);
    if (fd < 0) return NG_ERROR_PLATFORM_SPECIFIC;
    for (size_t at = 0; at < len;) {
        ssize_t wrote = write(fd, data + at, len - at);
        if (wrote < 0 && errno == EINTR) continue;
        if (wrote <= 0) {
            close(fd);
            return NG_ERROR_PLATFORM_SPECIFIC;
        }
        at += (size_t)wrote;
    }
    gchar* path = g_strdup_printf("/proc/self/fd/%d", fd);
    FcBool added = FcConfigAppFontAddFile(NULL, (const FcChar8*)path);
    g_free(path);
    if (!added) {
        close(fd);
        return NG_ERROR_PLATFORM_SPECIFIC;
    }
    PangoFontMap* map = pango_cairo_font_map_get_default();
    if (PANGO_IS_FC_FONT_MAP(map)) pango_fc_font_map_config_changed(PANGO_FC_FONT_MAP(map));
    return NG_SUCCESS;
}

int ng_linux_set_native_font(const char* family, float size, int weight, int italic) {
    g_free(g_native_css);
    g_native_css = family ? ng_linux_native_font_css(family, size, weight, italic) : NULL;
    ng_linux_apply_native_font();
    return NG_SUCCESS;
}

int ng_linux_init(void) {
    if (!gtk_initialized) {
        int argc = 0;
        char **argv = NULL;
        gtk_init(&argc, &argv);
        gtk_initialized = TRUE;
        ng_linux_apply_native_font();
        ng_linux_watch_theme();
        ng_linux_watch_keyboard();
        ng_linux_watch_signals();
        ng_linux_watch_memory();
    }
    return NG_SUCCESS;
}

void ng_linux_cleanup(void) {
    if (gtk_initialized) {
        if (memory_monitor) {
            g_signal_handler_disconnect(memory_monitor, memory_handler);
            g_clear_object(&memory_monitor);
        }
        gtk_initialized = FALSE;
    }
}

gboolean ng_linux_is_initialized(void) {
    return gtk_initialized;
}

static GSettings* ng_linux_interface_settings(void) {
    static gboolean looked = FALSE;
    static GSettings* settings = NULL;
    if (looked) return settings;
    looked = TRUE;
    GSettingsSchemaSource* source = g_settings_schema_source_get_default();
    if (!source) return NULL;
    GSettingsSchema* schema = g_settings_schema_source_lookup(source, "org.gnome.desktop.interface", TRUE);
    if (!schema) return NULL;
    if (g_settings_schema_has_key(schema, "color-scheme")) {
        settings = g_settings_new("org.gnome.desktop.interface");
    }
    g_settings_schema_unref(schema);
    return settings;
}

void ng_linux_beep(void) {
    GdkDisplay* display = gdk_display_get_default();
    if (display) gdk_display_beep(display);
}

int ng_linux_prefers_dark(void) {
    GSettings* desktop = ng_linux_interface_settings();
    if (desktop) {
        gchar* scheme = g_settings_get_string(desktop, "color-scheme");
        int chosen = g_strcmp0(scheme, "prefer-dark") == 0 ? 1 : g_strcmp0(scheme, "prefer-light") == 0 ? 0 : -1;
        g_free(scheme);
        if (chosen >= 0) return chosen;
    }
    GtkSettings* settings = gtk_settings_get_default();
    if (!settings) return desktop ? 0 : -1;
    gboolean dark = FALSE;
    gchar* theme = NULL;
    g_object_get(settings, "gtk-application-prefer-dark-theme", &dark, "gtk-theme-name", &theme, NULL);
    if (theme) {
        gchar* lower = g_ascii_strdown(theme, -1);
        if (strstr(lower, "dark")) dark = TRUE;
        g_free(lower);
        g_free(theme);
    }
    return dark ? 1 : 0;
}

static int g_theme_dark = -1;

static void ng_linux_theme_check(void) {
    int dark = ng_linux_prefers_dark();
    if (dark < 0 || dark == g_theme_dark) return;
    gboolean known = g_theme_dark >= 0;
    g_theme_dark = dark;
    if (known) ng_invoke_theme_changed(dark);
}

static void ng_linux_on_gtk_setting(GObject* object, GParamSpec* spec, gpointer data) {
    (void)object;
    (void)spec;
    (void)data;
    ng_linux_theme_check();
}

static void ng_linux_on_desktop_setting(GSettings* settings, gchar* key, gpointer data) {
    (void)settings;
    (void)key;
    (void)data;
    ng_linux_theme_check();
}

static void ng_linux_watch_theme(void) {
    GtkSettings* settings = gtk_settings_get_default();
    if (settings) {
        g_signal_connect(settings, "notify::gtk-theme-name", G_CALLBACK(ng_linux_on_gtk_setting), NULL);
        g_signal_connect(settings, "notify::gtk-application-prefer-dark-theme",
                         G_CALLBACK(ng_linux_on_gtk_setting), NULL);
    }
    GSettings* desktop = ng_linux_interface_settings();
    if (desktop) {
        g_signal_connect(desktop, "changed::color-scheme", G_CALLBACK(ng_linux_on_desktop_setting), NULL);
    }
    g_theme_dark = ng_linux_prefers_dark();
}

int ng_linux_reduced_motion(void) {
    GtkSettings* settings = gtk_settings_get_default();
    if (!settings) return 0;
    gboolean enabled = TRUE;
    g_object_get(settings, "gtk-enable-animations", &enabled, NULL);
    return enabled ? 0 : 1;
}

void ng_linux_double_click(unsigned int* ms, float* distance) {
    GtkSettings* settings = gtk_settings_get_default();
    if (!settings) return;
    gint time = 0;
    gint wander = 0;
    g_object_get(settings, "gtk-double-click-time", &time, "gtk-double-click-distance", &wander, NULL);
    if (time > 0) *ms = (unsigned int)time;
    if (wander > 0) *distance = (float)wander;
}
