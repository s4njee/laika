"""Finder layout for the Laika disk image."""

from pathlib import Path

root = Path(defines["root"])
files = [defines["app"], str(root / "LICENSE")]
symlinks = {"Applications": "/Applications"}
background = str(root / "packaging/macos/dmg-background.png")
icon = str(root / "assets/AppIcon.icns")
window_rect = ((160, 160), (560, 300))
icon_size = 84
text_size = 13
icon_locations = {"Laika.app": (155, 163), "Applications": (405, 163), "LICENSE": (280, 239)}
