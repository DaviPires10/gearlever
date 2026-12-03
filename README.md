# Gear Lever


<p align="center">
  <img width="150" src="data/icons/hicolor/scalable/apps/it.mijorus.gearlever.svg">
</p>

<p align="center"><a href="https://github.com/mijorus/gearlever/releases/latest"><img width="180" src="https://img.shields.io/github/v/release/mijorus/gearlever" alt="Latest release"></a></p>

## Documentation
https://gearlever.mijorus.it


## Features
- Integrate AppImages into your app menu with **just one click**
- **Drag and drop** files directly from your file manager
- Keep all the AppImages organized in a custom folder
- Open new AppImages directly with Gear lever
- **Manage updates**: keep older versions installed or replace them with the latest release
- Save CLI apps with their executable name automatically
- Modern and Fresh UI

## Download

Grab the latest `gearlever-<version>-<arch>.AppImage` from the
[releases page](https://github.com/mijorus/gearlever/releases), make it
executable and run it:

```sh
chmod +x gearlever-*.AppImage
./gearlever-*.AppImage
```

The AppImage bundles Gear Lever's Rust binary and its data files. It requires
GTK 4 and libadwaita 1.6+ to be available on the host; these are already
installed on most modern desktops.

To install it for your user, you can use
[AppImageLauncher](https://github.com/TheAssassin/AppImageLauncher) or integrate
it with Gear Lever itself.

## CLI
Starting from version 3.0.0, Gear Lever includes some useful command line tools to manage your AppImages. The CLI uses the same logics as the UI.

Please use `./gearlever-*.AppImage --help` to get an updated version of this help screen

```sh
Usage: gearlever [OPTION...]
# OR ./gearlever-*.AppImage [OPTION...]


--integrate         Integrate an AppImage file
--update            Update an AppImage file
--remove            Trashes an AppImage, its .desktop file and icons
--list-installed    List integrated apps
--list-updates      List available updates
--set-update-source Set/Unset a custom update source
--fetch-updates     Fetch updates in the background and sends a desktop notification, used on system startup

```

Use `--json` with the list commands to get machine-readable JSON documents:

```sh
./gearlever-*.AppImage --list-installed --json
./gearlever-*.AppImage --list-updates --json
```

The documents have `schema_version: 1` and an `installed` or `updates` array.
Each entry contains its name, path, desktop ID, current and available versions,
download size, update manager, whether its source is embedded, and whether the
AppImage is running. Unavailable metadata is reported as `null`; an empty list
is represented by an empty array.

For an improved user experience, add the following line to your `.bashrc` file

```sh
alias gearlever='/path/to/gearlever-*.AppImage'
```

##  Support me
<a href="https://ko-fi.com/mijorus" align="center">
  <img width="250" src="https://mijorus.it/kofi-support.png">
</a>

## Changelog
[Open changelog](https://gearlever.mijorus.it/changelog)

## Building and running

```sh
# Build the AppImage
./build-aux/build-appimage.sh

# Run it
./dist/gearlever-*-x86_64.AppImage
```

The output is written to `dist/`. See the header of
`build-aux/build-appimage.sh` for the required build dependencies and the
supported environment variables.

You can also build and run the application directly with meson:

```sh
meson setup builddir --prefix=/usr
meson compile -C builddir
meson install -C builddir
```

Or with Cargo:

```sh
cargo build --release
cargo run --release
```

## Tests

```sh
cargo test
```

The integration tests smoke-test the command-line interface. The AppImage
integration suite can still be run manually against the test files from
<https://github.com/mijorus/gearlever-test-files>.
