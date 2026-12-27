#include "keyboard.h"
#include "common/input.h"
#include "common/rust_callbacks.h"
#include <gdk/gdkkeysyms.h>

static guint8 last_group = 0;
static gboolean types_latin = TRUE;

static GdkKeymap* keymap(void) {
    GdkDisplay* display = gdk_display_get_default();
    return display ? gdk_keymap_get_for_display(display) : NULL;
}

/* Whether some key gives a Latin `a` in the layout group of the last key. */
static void find_latin(void) {
    GdkKeymap* map = keymap();
    GdkKeymapKey* keys = NULL;
    gint count = 0;
    if (!map || !gdk_keymap_get_entries_for_keyval(map, GDK_KEY_a, &keys, &count)) return;
    gboolean any = FALSE;
    for (gint i = 0; i < count && !any; i++) any = keys[i].group == last_group;
    types_latin = any;
    g_free(keys);
}

static void on_state_changed(GdkKeymap* map, gpointer data) {
    (void)map;
    (void)data;
    ng_invoke_keyboard_changed();
}

static void on_keys_changed(GdkKeymap* map, gpointer data) {
    find_latin();
    on_state_changed(map, data);
}

void ng_linux_watch_keyboard(void) {
    GdkKeymap* map = keymap();
    if (!map) return;
    g_signal_connect(map, "state-changed", G_CALLBACK(on_state_changed), NULL);
    g_signal_connect(map, "keys-changed", G_CALLBACK(on_keys_changed), NULL);
    find_latin();
}

void ng_linux_keyboard_key(GdkEventKey* event) {
    if (event->group == last_group) return;
    last_group = event->group;
    find_latin();
    ng_invoke_keyboard_changed();
}

unsigned int ng_linux_keyboard_state(void) {
    GdkKeymap* map = keymap();
    unsigned int state = 0;
    if (map && gdk_keymap_get_caps_lock_state(map)) state |= NG_KEYBOARD_CAPS_LOCK;
    if (!types_latin) state |= NG_KEYBOARD_NON_LATIN;
    return state;
}
