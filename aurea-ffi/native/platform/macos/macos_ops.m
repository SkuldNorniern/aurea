#import "platform/macos.h"
#ifdef NG_FEATURE_DIALOG
#import "dialog.h"
#endif
#import "common/platform_ops.h"
#ifdef NG_FEATURE_CLIPBOARD
#import "common/clipboard.h"
#import "clipboard.h"
#endif
#import "common/errors.h"
#import "window.h"
#import "keyboard.h"
#import "chrome.h"
#ifdef NG_FEATURE_MENU
#import "menu.h"
#endif
#import "elements.h"
#ifdef NG_FEATURE_EMBED
#import "swiftui_host.h"
#endif
#import "utils.h"
#ifdef NG_FEATURE_TRAY
#import "tray.h"
#endif

static const ng_platform_ops_t macos_ops = {
    .init = ng_macos_init,
    .reduced_motion = ng_macos_reduced_motion,
    .double_click = ng_macos_double_click,
    .prefers_dark = ng_macos_prefers_dark,
    .beep = ng_macos_beep,
    .set_native_font = ng_macos_set_native_font,
    .add_native_font = ng_macos_add_native_font,
    .locales = ng_macos_locales,
    .cleanup = ng_macos_cleanup,
    .run = ng_macos_run,
    .poll_events = ng_macos_poll_events,
    .wait_events = ng_macos_wait_events,
    .request_frame = ng_macos_request_frame,
    .frame_idle = ng_macos_frame_idle,
    .create_window = ng_macos_create_window,
    .create_window_with_type = ng_macos_create_window_with_type,
    .create_sheet = ng_macos_create_sheet,
    .destroy_window = ng_macos_destroy_window,
    .destroy_element = ng_macos_destroy_element,
    .detach_element = ng_macos_detach_element,
    .element_released_to_parent = ng_macos_element_released_to_parent,
    .element_retain = ng_macos_element_retain,
    .element_release = ng_macos_element_release,
    .element_set_change_id = ng_macos_element_set_change_id,
    .element_set_visible = ng_macos_element_set_visible,
    .element_set_min_size = ng_macos_element_set_min_size,
    .element_set_accessible_name = ng_macos_element_set_accessible_name,
    .element_set_tooltip = ng_macos_element_set_tooltip,
    .box_set_spacing = ng_macos_box_set_spacing,
    .box_set_padding = ng_macos_box_set_padding,
    .element_set_enabled = ng_macos_element_set_enabled,
    .element_watch_destroy = ng_macos_element_watch_destroy,
#ifdef NG_FEATURE_WIDGETS
    .text_unit = ng_macos_text_unit,
    .text_get_selection = ng_macos_text_get_selection,
    .text_set_selection = ng_macos_text_set_selection,
    .text_replace = ng_macos_text_replace,
    .text_undo = ng_macos_text_undo,
    .text_can_undo = ng_macos_text_can_undo,
    .text_set_feature = ng_macos_text_set_feature,
#endif
    .window_set_title = ng_macos_window_set_title,
    .window_set_icon_rgba = ng_macos_window_set_icon_rgba,
    .window_set_size = ng_macos_window_set_size,
    .window_set_min_size = ng_macos_window_set_min_size,
    .window_get_size = ng_macos_window_get_size,
    .window_request_close = ng_macos_window_request_close,
    .window_is_focused = ng_macos_window_is_focused,
    .window_set_cursor_visible = ng_macos_window_set_cursor_visible,
    .window_set_cursor_grab = ng_macos_window_set_cursor_grab,
    .window_set_cursor_icon = ng_macos_window_set_cursor_icon,
    .window_set_cursor_rgba = ng_macos_window_set_cursor_rgba,
    .window_set_ime_cursor_area = ng_macos_window_set_ime_cursor_area,
    .window_set_ime_allowed = ng_macos_window_set_ime_allowed,
    .window_set_password_input = ng_macos_window_set_password_input,
    .keyboard_state = ng_macos_keyboard_state,
    .window_end_ime_composition = ng_macos_window_end_ime_composition,
    .window_set_shortcuts = ng_macos_window_set_shortcuts,
    .window_get_content_view = ng_macos_window_get_content_view,
    .window_show = ng_macos_window_show,
    .window_focus = ng_macos_window_focus,
    .window_hide = ng_macos_window_hide,
    .window_is_visible = ng_macos_window_is_visible,
    .window_occlusion = ng_macos_window_occlusion,
    .window_get_placement = ng_macos_window_get_placement,
    .window_request_attention = ng_macos_window_request_attention,
    .window_refresh_rate = ng_macos_window_refresh_rate,
    .window_set_placement = ng_macos_window_set_placement,
    .window_set_fullscreen = ng_macos_window_set_fullscreen,
    .window_set_title_bar = ng_macos_window_set_title_bar,
    .window_command = ng_macos_window_command,
    .window_under_pointer = ng_macos_window_under_pointer,
    .window_is_fullscreen = ng_macos_window_is_fullscreen,
    .window_move_to_monitor = ng_macos_window_move_to_monitor,
    .window_monitor = ng_macos_window_monitor,
    .monitor_count = ng_macos_monitor_count,
    .monitor_get = ng_macos_monitor_get,
    .window_set_position = ng_macos_window_set_position,
    .window_get_position = ng_macos_window_get_position,
#ifdef NG_FEATURE_MENU
    .create_menu = ng_macos_create_menu,
    .destroy_menu = ng_macos_destroy_menu,
    .attach_menu = ng_macos_attach_menu,
    .add_menu_item = ng_macos_add_menu_item,
    .add_menu_separator = ng_macos_add_menu_separator,
    .add_menu_check_item = ng_macos_add_menu_check_item,
    .menu_item_set_enabled = ng_macos_menu_item_set_enabled,
    .menu_item_set_checked = ng_macos_menu_item_set_checked,
    .menu_item_set_title = ng_macos_menu_item_set_title,
    .menu_item_set_icon = ng_macos_menu_item_set_icon,
    .menu_item_set_badge = ng_macos_menu_item_set_badge,
    .menu_item_remove = ng_macos_menu_item_remove,
    .menu_clear = ng_macos_menu_clear,
    .menu_move_last = ng_macos_menu_move_last,
    .create_submenu = ng_macos_create_submenu,
    .menu_set_submenu_title = ng_macos_menu_set_submenu_title,
#endif
#ifdef NG_FEATURE_WIDGETS
    .create_button = ng_macos_create_button,
    .button_invalidate = ng_macos_button_invalidate,
    .create_label = ng_macos_create_label,
    .label_invalidate = ng_macos_label_invalidate,
    .label_set_text = ng_macos_label_set_text,
    .label_set_style = ng_macos_label_set_style,
#endif
    .create_box = ng_macos_create_box,
    .box_invalidate = ng_macos_box_invalidate,
    .box_add = ng_macos_box_add,
    .set_window_content = ng_macos_set_window_content,
#ifdef NG_FEATURE_WIDGETS
    .create_split_view = ng_macos_create_split_view,
    .split_view_add = ng_macos_split_view_add,
    .split_view_set_divider_position = ng_macos_split_view_set_divider_position,
    .create_scroll_view = ng_macos_create_scroll_view,
    .scroll_view_set_content = ng_macos_scroll_view_set_content,
    .scroll_view_set_scrollbar = ng_macos_scroll_view_set_scrollbar,
#endif
#ifdef NG_FEATURE_WIDGETS
    .create_text_editor = ng_macos_create_text_editor,
    .text_editor_invalidate = ng_macos_text_editor_invalidate,
    .create_text_view = ng_macos_create_text_view,
    .text_view_invalidate = ng_macos_text_view_invalidate,
    .create_text_field = ng_macos_create_text_field,
    .create_search_field = ng_macos_create_search_field,
    .text_set_placeholder = ng_macos_text_set_placeholder,
    .set_text_content = ng_macos_set_text_content,
    .get_text_content = ng_macos_get_text_content,
    .free_text_content = ng_macos_free_text_content,
#endif
    .create_canvas = ng_macos_create_canvas,
    .canvas_invalidate = ng_macos_canvas_invalidate,
    .canvas_invalidate_rect = ng_macos_canvas_invalidate_rect,
    .canvas_update_buffer = ng_macos_canvas_update_buffer,
    .canvas_acquire_buffer = ng_macos_canvas_acquire_buffer,
    .canvas_present = ng_macos_canvas_present,
    .canvas_set_gpu_owned = ng_macos_canvas_set_gpu_owned,
    .canvas_get_size = ng_macos_canvas_get_size,
    .canvas_get_pixel_size = ng_macos_canvas_get_pixel_size,
    .canvas_get_window = ng_macos_canvas_get_window,
    .canvas_get_native_handle = ng_macos_canvas_get_native_handle,
    .get_scale_factor = ng_macos_get_scale_factor,
    .window_set_scale_factor_callback = ng_macos_window_set_scale_factor_callback,
    .window_set_lifecycle_callback = ng_macos_window_set_lifecycle_callback,
#ifdef NG_FEATURE_WIDGETS
    .create_image_view = ng_macos_create_image_view,
    .image_view_load_from_path = ng_macos_image_view_load_from_path,
    .image_view_load_from_data = ng_macos_image_view_load_from_data,
    .image_view_set_scaling = ng_macos_image_view_set_scaling,
    .image_view_get_size = ng_macos_image_view_get_size,
    .image_view_invalidate = ng_macos_image_view_invalidate,
#endif
#ifdef NG_FEATURE_WIDGETS
    .create_slider = ng_macos_create_slider,
    .slider_set_value = ng_macos_slider_set_value,
    .slider_get_value = ng_macos_slider_get_value,
    .slider_set_enabled = ng_macos_slider_set_enabled,
    .slider_invalidate = ng_macos_slider_invalidate,
    .create_checkbox = ng_macos_create_checkbox,
    .create_radio = ng_macos_create_radio,
    .create_spin_box = ng_macos_create_spin_box,
    .spin_box_get_value = ng_macos_spin_box_get_value,
    .spin_box_set_value = ng_macos_spin_box_set_value,
    .checkbox_set_checked = ng_macos_checkbox_set_checked,
    .checkbox_get_checked = ng_macos_checkbox_get_checked,
    .checkbox_set_enabled = ng_macos_checkbox_set_enabled,
    .checkbox_invalidate = ng_macos_checkbox_invalidate,
    .create_progress_bar = ng_macos_create_progress_bar,
    .progress_bar_set_value = ng_macos_progress_bar_set_value,
    .progress_bar_set_indeterminate = ng_macos_progress_bar_set_indeterminate,
    .progress_bar_set_enabled = ng_macos_progress_bar_set_enabled,
    .progress_bar_invalidate = ng_macos_progress_bar_invalidate,
    .create_combo_box = ng_macos_create_combo_box,
    .combo_box_add_item = ng_macos_combo_box_add_item,
    .combo_box_set_selected = ng_macos_combo_box_set_selected,
    .combo_box_get_selected = ng_macos_combo_box_get_selected,
    .combo_box_clear = ng_macos_combo_box_clear,
    .combo_box_set_enabled = ng_macos_combo_box_set_enabled,
    .combo_box_invalidate = ng_macos_combo_box_invalidate,
    .create_tab_bar = ng_macos_create_tab_bar,
    .tab_bar_add_tab = ng_macos_tab_bar_add_tab,
    .tab_bar_remove_tab = ng_macos_tab_bar_remove_tab,
    .tab_bar_set_selected = ng_macos_tab_bar_set_selected,
    .tab_bar_get_selected = ng_macos_tab_bar_get_selected,
    .tab_bar_invalidate = ng_macos_tab_bar_invalidate,
    .create_sidebar_list = ng_macos_create_sidebar_list,
    .sidebar_list_add_section = ng_macos_sidebar_list_add_section,
    .sidebar_list_add_item = ng_macos_sidebar_list_add_item,
    .sidebar_list_set_selected = ng_macos_sidebar_list_set_selected,
    .sidebar_list_get_selected = ng_macos_sidebar_list_get_selected,
    .sidebar_list_clear = ng_macos_sidebar_list_clear,
    .sidebar_list_invalidate = ng_macos_sidebar_list_invalidate,
    .create_table = ng_macos_create_table,
    .table_add_column = ng_macos_table_add_column,
    .table_insert_row = ng_macos_table_insert_row,
    .table_set_row = ng_macos_table_set_row,
    .table_remove_row = ng_macos_table_remove_row,
    .table_clear = ng_macos_table_clear,
    .table_set_selected = ng_macos_table_set_selected,
    .table_get_selected = ng_macos_table_get_selected,
    .create_row_list = ng_macos_create_row_list,
    .row_list_insert = ng_macos_row_list_insert,
    .row_list_remove = ng_macos_row_list_remove,
    .row_list_clear = ng_macos_row_list_clear,
    .row_list_set_selected = ng_macos_row_list_set_selected,
    .row_list_get_selected = ng_macos_row_list_get_selected,
#endif
#ifdef NG_FEATURE_EMBED
    .create_swiftui_host = ng_macos_try_create_swiftui_host,
#endif
#ifdef NG_FEATURE_DIALOG
    .file_dialog = ng_macos_file_dialog,
    .message_box = ng_macos_message_box,
    .color_dialog = ng_macos_color_dialog,
#endif
#ifdef NG_FEATURE_CLIPBOARD
    .get_clipboard_text = ng_macos_get_clipboard_text,
    .free_clipboard_text = ng_macos_free_clipboard_text,
    .set_clipboard_text = ng_macos_set_clipboard_text,
    .clipboard_formats = ng_macos_clipboard_formats,
    .clipboard_read = ng_macos_clipboard_read,
    .clipboard_write = ng_macos_clipboard_write,
#endif
    .window_set_hide_on_close = ng_macos_window_set_hide_on_close,
    .window_set_close_guard = ng_macos_window_set_close_guard,
#ifdef NG_FEATURE_TRAY
    .create_tray = ng_macos_create_tray,
    .destroy_tray = ng_macos_destroy_tray,
    .tray_set_icon_rgba = ng_macos_tray_set_icon_rgba,
    .tray_set_tooltip = ng_macos_tray_set_tooltip,
    .tray_add_item = ng_macos_tray_add_item,
    .tray_notify = ng_macos_tray_notify,
#endif
};

void macos_register_ops(void) {
    ng_platform_register_ops(&macos_ops);
}
