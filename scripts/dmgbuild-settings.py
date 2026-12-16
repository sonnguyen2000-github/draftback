# -*- coding: utf-8 -*-
format = "UDZO"
size = None
compression_level = 9

files = [defines["app"]]
symlinks = {"Applications": "/Applications"}

badge_icon = defines["icon"]
background = defines["background"]

window_rect = ((200, 140), (660, 400))
default_view = "icon-view"

show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False

arrange_by = None
grid_offset = (0, 0)
grid_spacing = 100
scroll_position = (0, 0)
label_pos = "bottom"
text_size = 13
icon_size = 128

icon_locations = {
    "Draftback.app": (185, 190),
    "Applications": (475, 190),
}
