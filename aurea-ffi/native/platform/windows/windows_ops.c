#include "common/platform_ops.h"
#ifdef NG_FEATURE_CLIPBOARD
#include "common/clipboard.h"
#include "platform/windows/clipboard.h"
#endif
#ifdef NG_FEATURE_DIALOG
#include "dialog.h"
#endif
#include "common/errors.h"
#include "platform/windows/utils.h"
#include "platform/windows/window.h"
#include "platform/windows/chrome.h"
#include "platform/windows/monitor.h"
#ifdef NG_FEATURE_MENU
#include "platform/windows/menu.h"
#endif
#ifdef NG_FEATURE_TRAY
#include "platform/windows/tray.h"
#endif
#include "platform/windows/ime.h"
#include "platform/windows/elements.h"

static int box_add_wrapper(NGHandle b, NGHandle e, float w) {
    return ng_windows_box_add_weighted(b, e, w);
}


static const ng_platform_ops_t windows_ops = {
    .init = ng_windows_init,
    .reduced_motion = ng_windows_reduced_motion,
    .double_click = ng_windows_double_click,
    .prefers_dark = ng_windows_prefers_dark,
    .beep = ng_windows_beep,
    .set_native_font = ng_windows_set_native_font,
    .add_native_font = ng_windows_add_native_font,
    .wheel_lines = ng_windows_wheel_lines,
    .locales = ng_windows_locales,
    .cleanup = ng_windows_cleanup,
    .run = ng_windows_run,
    .poll_events = ng_windows_poll_events,
    .wait_events = ng_windows_wait_events,
    .request_frame = ng_windows_request_frame,
    .create_window = ng_windows_create_window,
    .create_window_with_type = ng_windows_create_window_with_type,
    .create_sheet = ng_windows_create_sheet,
    .destroy_window = ng_windows_destroy_window,
    .destroy_element = ng_windows_destroy_element,
    .detach_element = ng_windows_detach_element,
    .window_set_title = ng_windows_window_set_title,
    .window_set_icon_rgba = ng_windows_window_set_icon_rgba,
    .window_set_size = ng_windows_window_set_size,
    .window_set_min_size = ng_windows_window_set_min_size,
    .window_get_size = ng_windows_window_get_size,
    .window_request_close = ng_windows_window_request_close,
    .window_is_focused = ng_windows_window_is_focused,
    .window_set_cursor_visible = ng_windows_window_set_cursor_visible,
    .window_set_cursor_grab = ng_windows_window_set_cursor_grab,
    .window_set_cursor_icon = ng_windows_window_set_cursor_icon,
    .window_set_cursor_rgba = ng_windows_window_set_cursor_rgba,
    .window_set_ime_cursor_area = ng_windows_window_set_ime_cursor_area,
    .window_set_ime_allowed = ng_windows_window_set_ime_allowed,
    .keyboard_state = ng_windows_keyboard_state,
    .window_end_ime_composition = ng_windows_window_end_ime_composition,
    .window_set_ime_text = ng_windows_window_set_ime_text,
    .window_set_shortcuts = ng_windows_window_set_shortcuts,
    .window_get_content_view = ng_windows_window_get_content_view,
    .window_show = ng_windows_window_show,
    .window_focus = ng_windows_window_focus,
    .window_hide = ng_windows_window_hide,
    .window_is_visible = ng_windows_window_is_visible,
    .window_occlusion = ng_windows_window_occlusion,
    .window_get_placement = ng_windows_window_get_placement,
    .window_request_attention = ng_windows_window_request_attention,
    .window_refresh_rate = ng_windows_window_refresh_rate,
    .window_set_placement = ng_windows_window_set_placement,
    .window_set_fullscreen = ng_windows_window_set_fullscreen,
    .window_set_title_bar = ng_windows_window_set_title_bar,
    .window_command = ng_windows_window_command,
    .window_under_pointer = ng_windows_window_under_pointer,
    .window_set_maximize_area = ng_windows_window_set_maximize_area,
    .window_is_fullscreen = ng_windows_window_is_fullscreen,
    .window_move_to_monitor = ng_windows_window_move_to_monitor,
    .window_monitor = ng_windows_window_monitor,
    .monitor_count = ng_windows_monitor_count,
    .monitor_get = ng_windows_monitor_get,
    .window_set_position = ng_windows_window_set_position,
    .window_get_position = ng_windows_window_get_position,
    .window_get_xcb_handle = NULL,
    .window_get_wayland_handle = NULL,
#ifdef NG_FEATURE_MENU
    .create_menu = ng_windows_create_menu,
    .destroy_menu = ng_windows_destroy_menu,
    .attach_menu = ng_windows_attach_menu,
    .add_menu_item = ng_windows_add_menu_item,
    .add_menu_separator = ng_windows_add_menu_separator,
    .create_submenu = ng_windows_create_submenu,
    .add_menu_check_item = ng_windows_add_menu_check_item,
    .menu_item_set_enabled = ng_windows_menu_item_set_enabled,
    .menu_item_set_checked = ng_windows_menu_item_set_checked,
    .menu_item_set_title = ng_windows_menu_item_set_title,
    .menu_item_set_icon = ng_windows_menu_item_set_icon,
    .menu_item_set_badge = ng_windows_menu_item_set_badge,
    .menu_item_remove = ng_windows_menu_item_remove,
    .menu_clear = ng_windows_menu_clear,
    .menu_move_last = ng_windows_menu_move_last,
    .window_set_menu_bar_visible = ng_windows_window_set_menu_bar_visible,
    .window_menu_bar_visible = ng_windows_window_menu_bar_visible,
    .menu_set_submenu_title = ng_windows_menu_set_submenu_title,
#endif
#ifdef NG_FEATURE_WIDGETS
    .create_button = ng_windows_create_button,
    .button_invalidate = ng_windows_button_invalidate,
    .create_label = ng_windows_create_label,
    .label_invalidate = ng_windows_label_invalidate,
    .label_set_text = ng_windows_label_set_text,
    .label_set_style = ng_windows_label_set_style,
#endif
    .element_set_change_id = ng_windows_element_set_change_id,
    .element_set_visible = ng_windows_element_set_visible,
    .element_set_min_size = ng_windows_element_set_min_size,
    .element_set_accessible_name = ng_windows_element_set_accessible_name,
    .element_set_tooltip = ng_windows_element_set_tooltip,
    .box_set_spacing = ng_windows_box_set_spacing,
    .box_set_padding = ng_windows_box_set_padding,
    .creation_parent = ng_windows_creation_parent,
    .element_set_enabled = ng_windows_element_set_enabled,
    .element_watch_destroy = ng_windows_element_watch_destroy,
#ifdef NG_FEATURE_WIDGETS
    .text_unit = ng_windows_text_unit,
    .text_get_selection = ng_windows_text_get_selection,
    .text_set_selection = ng_windows_text_set_selection,
    .text_replace = ng_windows_text_replace,
    .text_undo = ng_windows_text_undo,
    .text_can_undo = ng_windows_text_can_undo,
    .text_set_feature = ng_windows_text_set_feature,
#endif
    .create_box = ng_windows_create_box,
    .box_invalidate = ng_windows_box_invalidate,
    .box_add = box_add_wrapper,
    .set_window_content = ng_windows_set_window_content,
#ifdef NG_FEATURE_WIDGETS
    .create_split_view = ng_windows_create_split_view,
    .split_view_add = ng_windows_split_view_add,
    .split_view_set_divider_position = ng_windows_split_view_set_divider_position,
    .create_scroll_view = ng_windows_create_scroll_view,
    .scroll_view_set_content = ng_windows_scroll_view_set_content,
    .scroll_view_set_scrollbar = ng_windows_scroll_view_set_scrollbar,
#endif
#ifdef NG_FEATURE_WIDGETS
    .create_text_editor = ng_windows_create_text_editor,
    .text_editor_invalidate = ng_windows_text_editor_invalidate,
    .create_text_view = ng_windows_create_text_view,
    .text_view_invalidate = ng_windows_text_view_invalidate,
    .create_text_field = ng_windows_create_text_field,
    .create_search_field = ng_windows_create_text_field,
    .text_set_placeholder = ng_windows_text_set_placeholder,
    .set_text_content = ng_windows_set_text_content,
    .get_text_content = ng_windows_get_text_content,
    .free_text_content = ng_windows_free_text_content,
#endif
    .create_canvas = ng_windows_create_canvas,
    .canvas_invalidate = ng_windows_canvas_invalidate,
    .canvas_invalidate_rect = ng_windows_canvas_invalidate_rect,
    .canvas_update_buffer = ng_windows_canvas_update_buffer,
    .canvas_set_gpu_owned = ng_windows_canvas_set_gpu_owned,
    .canvas_get_size = ng_windows_canvas_get_size,
    .canvas_get_pixel_size = ng_windows_canvas_get_pixel_size,
    .canvas_get_window = ng_windows_canvas_get_window,
    .canvas_get_native_handle = ng_windows_canvas_get_native_handle,
    .canvas_get_xcb_handle = NULL,
    .canvas_get_wayland_handle = NULL,
    .get_scale_factor = ng_windows_get_scale_factor,
    .window_set_scale_factor_callback = ng_windows_window_set_scale_factor_callback,
    .window_set_scale_override = ng_windows_window_set_scale_override,
    .window_set_lifecycle_callback = ng_windows_window_set_lifecycle_callback,
#ifdef NG_FEATURE_WIDGETS
    .create_image_view = ng_windows_create_image_view,
    .image_view_load_from_path = ng_windows_image_view_load_from_path,
    .image_view_load_from_data = ng_windows_image_view_load_from_data,
    .image_view_set_scaling = ng_windows_image_view_set_scaling,
    .image_view_get_size = ng_windows_image_view_get_size,
    .image_view_invalidate = ng_windows_image_view_invalidate,
#endif
#ifdef NG_FEATURE_WIDGETS
    .create_slider = ng_windows_create_slider,
    .slider_set_value = ng_windows_slider_set_value,
    .slider_get_value = ng_windows_slider_get_value,
    .slider_set_enabled = ng_windows_slider_set_enabled,
    .slider_invalidate = ng_windows_slider_invalidate,
    .create_checkbox = ng_windows_create_checkbox,
    .create_radio = ng_windows_create_radio,
    .create_spin_box = ng_windows_create_spin_box,
    .spin_box_get_value = ng_windows_spin_box_get_value,
    .spin_box_set_value = ng_windows_spin_box_set_value,
    .checkbox_set_checked = ng_windows_checkbox_set_checked,
    .checkbox_get_checked = ng_windows_checkbox_get_checked,
    .checkbox_set_enabled = ng_windows_checkbox_set_enabled,
    .checkbox_invalidate = ng_windows_checkbox_invalidate,
    .create_progress_bar = ng_windows_create_progress_bar,
    .progress_bar_set_value = ng_windows_progress_bar_set_value,
    .progress_bar_set_indeterminate = ng_windows_progress_bar_set_indeterminate,
    .progress_bar_set_enabled = ng_windows_progress_bar_set_enabled,
    .progress_bar_invalidate = ng_windows_progress_bar_invalidate,
    .create_combo_box = ng_windows_create_combo_box,
    .combo_box_add_item = ng_windows_combo_box_add_item,
    .combo_box_set_selected = ng_windows_combo_box_set_selected,
    .combo_box_get_selected = ng_windows_combo_box_get_selected,
    .combo_box_clear = ng_windows_combo_box_clear,
    .combo_box_set_enabled = ng_windows_combo_box_set_enabled,
    .combo_box_invalidate = ng_windows_combo_box_invalidate,
    .create_tab_bar = ng_windows_create_tab_bar,
    .tab_bar_add_tab = ng_windows_tab_bar_add_tab,
    .tab_bar_remove_tab = ng_windows_tab_bar_remove_tab,
    .tab_bar_set_selected = ng_windows_tab_bar_set_selected,
    .tab_bar_get_selected = ng_windows_tab_bar_get_selected,
    .tab_bar_invalidate = ng_windows_tab_bar_invalidate,
    .create_sidebar_list = ng_windows_create_sidebar_list,
    .sidebar_list_add_section = ng_windows_sidebar_list_add_section,
    .sidebar_list_add_item = ng_windows_sidebar_list_add_item,
    .sidebar_list_set_selected = ng_windows_sidebar_list_set_selected,
    .sidebar_list_get_selected = ng_windows_sidebar_list_get_selected,
    .sidebar_list_clear = ng_windows_sidebar_list_clear,
    .sidebar_list_invalidate = ng_windows_sidebar_list_invalidate,
    .create_table = ng_windows_create_table,
    .table_add_column = ng_windows_table_add_column,
    .table_insert_row = ng_windows_table_insert_row,
    .table_set_row = ng_windows_table_set_row,
    .table_remove_row = ng_windows_table_remove_row,
    .table_clear = ng_windows_table_clear,
    .table_set_selected = ng_windows_table_set_selected,
    .table_get_selected = ng_windows_table_get_selected,
    .create_row_list = ng_windows_create_row_list,
    .row_list_insert = ng_windows_row_list_insert,
    .row_list_remove = ng_windows_row_list_remove,
    .row_list_clear = ng_windows_row_list_clear,
    .row_list_set_selected = ng_windows_row_list_set_selected,
    .row_list_get_selected = ng_windows_row_list_get_selected,
#endif
#ifdef NG_FEATURE_DIALOG
    .file_dialog = ng_windows_file_dialog,
    .message_box = ng_windows_message_box,
    .color_dialog = ng_windows_color_dialog,
#endif
#ifdef NG_FEATURE_CLIPBOARD
    .get_clipboard_text = ng_windows_get_clipboard_text,
    .free_clipboard_text = ng_windows_free_clipboard_text,
    .set_clipboard_text = ng_windows_set_clipboard_text,
    .clipboard_formats = ng_windows_clipboard_formats,
    .clipboard_read = ng_windows_clipboard_read,
    .clipboard_write = ng_windows_clipboard_write,
#endif
    .window_set_hide_on_close = ng_windows_window_set_hide_on_close,
    .window_set_close_guard = ng_windows_window_set_close_guard,
#ifdef NG_FEATURE_TRAY
    .create_tray = ng_windows_tray_create,
    .destroy_tray = ng_windows_tray_destroy,
    .tray_set_icon_rgba = ng_windows_tray_set_icon_rgba,
    .tray_set_tooltip = ng_windows_tray_set_tooltip,
    .tray_add_item = ng_windows_tray_add_item,
    .tray_notify = ng_windows_tray_notify,
#endif
};

void windows_register_ops(void) {
    ng_platform_register_ops(&windows_ops);
}
