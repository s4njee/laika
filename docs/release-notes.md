Laika desktop builds for macOS, Linux, and Windows.

| Platform | Download |
| --- | --- |
| macOS, Apple Silicon and Intel | `*-macos-universal.dmg` |
| Linux, x86-64 | `*-linux-x64.AppImage` |
| Windows, x86-64 | `*-windows-x64.zip` |

### macOS

Open the DMG, drag **Laika** into **Applications**, then open Laika from Applications.
For the unnotarized preview, approve only the copy from this release page.

1. On macOS 15 or later, try to open Laika and dismiss the alert with **Done**. Open **System Settings → Privacy & Security**, scroll to **Security**, then click **Open Anyway** beside Laika. Confirm **Open Anyway** and authenticate if prompted.
2. On macOS 14 and earlier, Control-click **Laika** in Finder, choose **Open**, then click **Open** in the confirmation.

[![Apple’s screenshot of the Open Anyway button in Privacy & Security](https://cdsassets.apple.com/live/7WUAS350/images/macos/sequoia/macos-sequoia-system-settings-privacy-and-security-open-app-anyway.png)](https://support.apple.com/en-us/102445#openanyway)

### Linux

Put the AppImage where you want to keep it. In GNOME Files, right-click it, open **Properties → Permissions**, and turn on **Executable as Program**. Then double-click the file. The first run adds **Laika** to the apps menu for your account. If you move the file later, open it once at the new location to update the shortcut.

The AppImage targets Ubuntu 24.04–class systems with working FUSE and a Vulkan-capable graphics stack. The `.tar.gz` remains available for packagers. It contains `Laika/laika` and its companion `lensfun` directory.

### Windows

Extract the ZIP and run `Laika.exe` from the extracted folder with the `lensfun` data alongside it. The Windows binary is unsigned.

Core Image RAW decoding, Apple Photos integration and Apple-only metadata support are available on macOS.

`SHA256SUMS.txt` covers all downloadable packages.
