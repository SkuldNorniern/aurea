#ifndef NATIVE_GUI_MACOS_CHROME_H
#define NATIVE_GUI_MACOS_CHROME_H

#import "common/platform_api.h"

int ng_macos_window_set_title_bar(NGHandle window, int custom);
int ng_macos_window_command(NGHandle window, int command);

#endif
