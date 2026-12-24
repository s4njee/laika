# Desktop packaging

V01 covers macOS and Linux. The Windows installer and winget manifest are deferred.

Desktop builds use CMake and a C++ toolchain to build the bundled JPEG XL encoder.
The publishing transport also uses Perl and make to build its bundled OpenSSL.

Laika checks the user-installed FFmpeg tools at startup on macOS and Linux. FFmpeg and FFprobe
support clip rendering and import, and FFplay supplies audio in Loupe and slideshows.
H.264, HEVC and VP9 export need the appropriate encoders in the installed build.
[FFmpeg setup](../docs/help/video.md#set-up-ffmpeg)

### FFmpeg distribution decision (W53 / S24)

Use user-installed FFmpeg for this release. Laika launches the executables as separate
processes and opens platform installation resources in the browser on request. Package payloads
and Laika’s download services exclude FFmpeg. A Flatpak can use tools available inside its
sandbox. The AppImage and tarball can use the distribution’s tools.

FFmpeg’s default build is LGPL 2.1 or later. Enabling GPL components such as `libx264`
and `libx265`, used by Laika’s H.264 and HEVC presets, changes the binary’s license to GPL.
The exact version depends on the configure flags and dependencies. FFmpeg upstream marks
`--enable-nonfree` builds as unredistributable. Any future distribution would require a
review of the pinned build’s flags, source and notices, its codec licenses and patent terms,
and its platform signing. An in-app download would also require its own Privacy approval
under DV2. [FFmpeg license and legal considerations](https://www.ffmpeg.org/legal.html) ·
[FFmpeg build licensing](https://ffmpeg.org/doxygen/trunk/md_LICENSE.html)

Linux printing uses the desktop portal’s Print interface. [XDG Desktop Portal Print](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Print.html)

## macOS DMG

On a Mac with Xcode command-line tools, install the pinned DMG builder in a virtual environment,
build the app, and package it for that Mac. The release workflow combines the Apple Silicon
and Intel executables with `lipo` before signing and packaging the universal DMG.

```sh
python3 -m venv target/dmgbuild
target/dmgbuild/bin/pip install --require-hashes --only-binary=:all: -r packaging/macos/requirements.txt
cargo build --locked --release --bin laika
LAIKA_DMGBUILD="$PWD/target/dmgbuild/bin/dmgbuild" ./scripts/package-macos.sh release '' release-assets/Laika.dmg
```

For a notarized build, set `LAIKA_MAC_SIGN_IDENTITY` to the installed **Developer ID Application**
identity and `LAIKA_MAC_NOTARY_PROFILE` to the credentials profile stored by `xcrun notarytool`.
For a profile and identity in a dedicated keychain, also set `LAIKA_MAC_KEYCHAIN` to its path.

The release workflow imports a Developer ID Application `.p12` and a team App Store Connect API
key into a temporary signing setup when these GitHub Actions secrets are configured together.

| Secret | Contents |
| --- | --- |
| `LAIKA_MAC_CERTIFICATE_B64` | Base64-encoded `.p12` with the Developer ID Application certificate and private key |
| `LAIKA_MAC_CERTIFICATE_PASSWORD` | Password for the `.p12` export |
| `LAIKA_MAC_NOTARY_KEY_B64` | Base64-encoded App Store Connect `.p8` key |
| `LAIKA_MAC_NOTARY_KEY_ID` | App Store Connect key ID |
| `LAIKA_MAC_NOTARY_ISSUER` | App Store Connect issuer UUID |

With no signing secrets, the workflow builds an ad hoc signed preview DMG.

## Linux AppImage and tarball

Use the x86-64 release binary built on Ubuntu 24.04 with the dependencies in the release workflow.
AVIF decoding uses dav1d. Build with `libdav1d-dev`. The AppImage includes the shared library,
and the packager tarball uses the distribution's dav1d runtime package.

USB media import builds against GLib (`libglib2.0-dev` on Ubuntu). On the desktop, install
`gvfs-backends` for MTP, PTP and iPhone devices.

For HEIC and HEIF, Laika loads the system libheif and its available HEVC codecs at runtime.
On Ubuntu, `libheif1` provides libheif, `libheif-plugin-libde265` provides the decoder, and
`libheif-plugin-x265` provides the encoder. The release archives omit these packages.
[Ubuntu x265 encoder package](https://packages.ubuntu.com/noble/libheif-plugin-x265)

```sh
./scripts/package-linux.sh target/release/laika release-assets/Laika-linux-x64
```

## Linux Flatpak

Build from the repository root with Flatpak, Flatpak Builder, and the Flathub remote set up.
Cargo prepares the locked dependencies before Flatpak Builder compiles in its offline sandbox.
The manifest grants access to home and removable media for Laika's catalogs and referenced photos.
Network access is available to Laika’s Privacy features. Automatic update checks and network
publishing are off by default. Server credentials use the desktop’s Secret portal in the
sandbox. [XDG Desktop Portal Secret](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Secret.html)
The Freedesktop SDK and runtime provide dav1d. HEIC and HEIF need libheif and the relevant
HEVC codec available inside the sandbox.

```sh
cargo vendor --locked target/flatpak-vendor
flatpak-builder --user --install-deps-from=flathub --state-dir=target/flatpak-state --repo=target/flatpak-repo \
  target/flatpak-build packaging/dev.laika.app.yml
flatpak build-bundle --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo \
  target/flatpak-repo target/Laika.flatpak dev.laika.app
```
