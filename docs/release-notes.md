Laika desktop builds for macOS, Linux, and Windows.

| Platform | Download |
| --- | --- |
| macOS, Apple Silicon | `*-macos-arm64.zip` |
| macOS, Intel | `*-macos-x64.zip` |
| Linux, x86-64 | `*-linux-x64.tar.gz` |
| Windows, x86-64 | `*-windows-x64.zip` |

Extract the archive before running it. On macOS, open `Laika.app`. On Linux, run `./laika` from the extracted `Laika` directory. On Windows, run `Laika.exe` from the extracted folder. Keep the bundled `lensfun` data alongside the Linux and Windows executables.

The Windows binary is unsigned and the macOS app is not Developer ID notarized. Linux builds target Ubuntu 24.04–class systems with a Vulkan-capable graphics stack. The Windows and Linux builds do not include the macOS Core Image RAW decoder, Apple Photos integration, or Apple-only metadata support.

`SHA256SUMS.txt` covers all downloadable archives.
