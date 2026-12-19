# Desktop packaging

V01 covers macOS and Linux. The Windows installer and winget manifest are deferred.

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

```sh
./scripts/package-linux.sh target/release/laika release-assets/Laika-linux-x64
```

## Linux Flatpak

Build from the repository root with Flatpak, Flatpak Builder, and the Flathub remote set up.
Cargo prepares the locked dependencies before Flatpak Builder compiles in its offline sandbox.
The manifest grants access to home and removable media for Laika's catalogs and referenced photos.

```sh
cargo vendor --locked target/flatpak-vendor
flatpak-builder --user --install-deps-from=flathub --state-dir=target/flatpak-state --repo=target/flatpak-repo \
  target/flatpak-build packaging/dev.laika.app.yml
flatpak build-bundle --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo \
  target/flatpak-repo target/Laika.flatpak dev.laika.app
```
