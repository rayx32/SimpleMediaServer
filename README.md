# Simple Media

A Rust media library and native [Slint](https://slint.dev/) TV client for the Raspberry Pi 4B. The client plays original files through mpv, with no browser or transcoding. The library and player work offline once installed.

![Slint Home with sample titles, artwork and playback progress](docs/home.png)

## Server and client

The Rust workspace builds three executables. You can build and run the server and client independently.

| Program | Source | Role |
| --- | --- | --- |
| `simple-media-server` | [crates/server](crates/server) | Headless library, SQLite database, USB drives, scanning, providers, playback sessions and streaming |
| `simple-media-client` | [crates/client](crates/client) | Slint interface, controller input, mpv and an authenticated API client |
| `simple-media` | [crates/app](crates/app) | Single-device launcher that reuses a running local service or starts one for the lifetime of the app |

[crates/shared](crates/shared) defines the request types, library items, playback details and local connection settings. The client and server both depend on this crate. Only the combined launcher depends on both applications.

To build just one program from the repository root, use its package name.

```sh
cargo build --locked -p simple-media-server
cargo build --locked -p simple-media-client
```

For separate processes, start `target/debug/simple-media-server` in one terminal, then `target/debug/simple-media-client` in another under the same account. Exiting the client leaves the server running. For one process, run `cargo run --locked -p simple-media`. Add `-- --windowed` to that command to test the UI in a window.

The client uses the authenticated loopback API in both setups. The server owns all library reads and writes. For a local movie it validates the path and gives it to the client for direct mpv playback. A paired client receives a stream and can save progress and load subtitles. Only the local client can administer the server. Keep the local administrator file `local.token` private and use the server's `token` command for remote pairing.

The server needs FFprobe for media inspection and UDisks2 for Linux USB management. The client needs mpv for playback. The server runs without Slint, a window system or a controller.

## SteamOS on an x86-64 handheld

Download [install-simple-media-steamos.sh](https://github.com/rayx32/SimpleMediaServer/releases/latest/download/install-simple-media-steamos.sh). It includes the combined Linux app. The first installation needs internet access and [Distrobox and Podman](https://distrobox.it/compatibility/). It installs the playback tools inside an Ubuntu 26.04 container and places the launcher in your home directory. [Distrobox shares the user’s home directory, external storage, display and audio](https://distrobox.it/usage/distrobox-create/).

1. In Steam, select **Power → Switch to Desktop**. Copy the installer to **Downloads** and open **Konsole**.
2. Run `bash ~/Downloads/install-simple-media-steamos.sh` as your regular user. The package installation commands run inside the container.
3. Open **Simple Media** from the applications menu. The server runs while this app is open. For an external drive, mount it in Dolphin first and select **Settings → Libraries → Add folder** in the app.
4. To use [Gaming Mode](https://help.steampowered.com/en/faqs/view/671A-4453-E8D2-323C), select **Add a Game → Add a Non-Steam Game** in desktop Steam. Choose **Simple Media** or browse to `~/.local/bin/simple-media-steamos`. Use native Linux mode, with Proton disabled. Launch from **Library → Non-Steam**.

The default install starts on demand. Pass `--desktop-autostart` to the installer to register a Desktop Mode sign-in launcher that respects **Settings → Start client on boot**. Gaming Mode still starts the app through Steam. This setup has not been verified on a physical ROG Ally.

To rebuild the installer locally on Ubuntu 26.04 x86-64, run `cargo build --locked --release -p simple-media` followed by `bash packaging/bundle-steamos.sh`. Copy the single script from `dist/`. It contains the executable and setup instructions. The library database, media files and credentials stay on the original computer.

## Install on the Pi

Use **Raspberry Pi OS 64-bit with Desktop, Bookworm or newer**. The installer needs internet access for system packages. The prebuilt installer includes all three ARM64 programs, so there is no Rust build on the Pi.

Download [install-simple-media-pi.sh](https://github.com/rayx32/SimpleMediaServer/releases/latest/download/install-simple-media-pi.sh) to your Pi. Open a terminal in that folder as your regular desktop user and run this command for an unattended TV setup.

```sh
bash install-simple-media-pi.sh --autologin
```

**Automatic desktop login gives anyone with physical access to the Pi access to this account.** Consider a dedicated media account. Omit `--autologin` to leave the current login policy unchanged. The script requests sudo for packages and the optional Raspberry Pi login change. Run it again to upgrade.

The app opens full screen. At each desktop sign-in the session helper starts the library service, tries the drives you selected and checks **Settings → Start client on boot**. This defaults to **On**. Turn it off to leave the desktop visible while the library keeps running. Open **Simple Media** from the applications menu to turn it back on. This switch leaves the OS login policy unchanged. To disable automatic login, use the [Raspberry Pi OS configuration tool](https://www.raspberrypi.com/documentation/computers/configuration.html).

![Startup preference in Settings](docs/settings.png)

## Play a movie

1. Plug in your Xbox controller over USB, or pair it once in the desktop Bluetooth settings if supported. Connect your movie drive to the Pi.
2. Open **Settings → USB drives** and select the volume. Enable **Mount at startup**. Choose **Mount now** if needed, then **Add a folder from this drive**.
3. Browse to your movie directory, choose **Use this folder → Movies** and wait for the scan. Repeat for other folders. **Settings → Libraries → Add folder** also accepts a typed path.
4. On **Home**, select a movie or open a show and select an episode. Press **B** to stop and return. The app remembers your position.
5. When ready, reboot the Pi to check that the library opens, the drive reconnects and **Resume** works with the controller.

Use unencrypted USB volumes with distinct filesystem UUIDs. Simple Media requests read-only mounts through UDisks2 and remembers each volume separately. An existing desktop mount keeps its original options. The desktop may independently mount drives. Stop playback and use **Unmount volume** before unplugging a drive. A missing drive keeps its library records. Removing a folder from the library discards its records and watch history, leaving the actual files alone.

## Browse shows and movies

Home shows the selected title’s backdrop, synopsis and metadata above the shelf. Press Up and Down or click the tabs to switch between **Recently Played**, **Movies** and **TV**. Empty sections are skipped. Press Left and Right to browse titles. Each section remembers its selection.

Recently Played shows the last episode you played for each series alongside your movies, newest first. A library scan does not count as playback.

Each section previews up to 20 titles. For a larger collection, select **Browse all** beside the tabs, press **X** on the Xbox controller or press **G** on the keyboard. The full grid shows 12 titles per page. Use **LB / RB**, **Page Up / Page Down** or the arrow buttons to change pages. Search always includes the full library.

Select a movie to play or resume it. A show opens directly to the most recently played season and episode, even after a completed episode. With no history it opens on Season 1, or the first available season. Use Left and Right to change seasons. Select the season name to choose from a list. On a controller, move up from the first episode to reach the selector. **B**, **Escape** or the Back button returns to your previous selection.

Open title options with the Xbox **View** button, the **I** key, a right-click on a card or the **•••** button. Options include the synopsis and actions for the selected movie, show or episode.

Choose **TV shows** when adding a TV folder. For example, a path like `Orbit (2025)/Season 1/Orbit.S01E03.mkv` identifies the series, season and episode. Numbered videos with title hints can also match a guide entry. A pilot numbered 00 triggers a DVD-order lookup when available. Featurettes and deleted scenes appear under **Extras**. A double episode in a single video has one play target.

The server gets series information, episode names, synopses and artwork from [TVmaze](https://www.tvmaze.com/api) under [CC BY-SA](https://creativecommons.org/licenses/by-sa/4.0/). It sends show titles to TVmaze, caches guides and artwork locally, and shows the series source in the title options. No API key is required for TV. Automatic updates can be switched off in **Settings → Online services → TV guides and artwork**. TMDB supplies movie metadata separately.

If a series is misidentified, select **Options → Identify series**. For an unmatched or incorrectly numbered episode, select **Options → Choose correct episode** in the episode list. Movie titles can also be edited in the title options. These changes affect the library only. The server never renames the original videos.

## Art, descriptions and subtitles

Go to **Settings → Online services** and open a credential field. Press **Ctrl+V** (**Command+V** on macOS) to paste from the client device's clipboard. The field stays masked by default. Press **Enter** or select **Done** to save. Select **Cancel** to discard. Saving an empty field clears that value.

On the controller, press **A** to type, **Y** for Shift, **X** to delete and **Menu** to save. Use **#+=** for more symbols.

![Controller keyboard for the TMDB credential](docs/keyboard.png)

- Enter your [TMDB API key or read token](https://www.themoviedb.org/settings/api) and select **Test TMDB connection**. Movie filenames such as `Signal Ridge (2025).mkv` help matching. To correct a result, use **Options → Find artwork and synopsis**. Local artwork can also come from a matching JPG, `poster.jpg` or `folder.jpg`.
- Enter an [OpenSubtitles API key](https://www.opensubtitles.com/en/consumers) and optionally your username and password. Set **Subtitle language** and select **Test OpenSubtitles**.
- During playback press **X** or **S**, select **Find online**, then choose a release. The player loads the downloaded subtitle immediately. The same menu adjusts timing and selects embedded tracks. **Auto-download a single match** is optional.

Provider searches send title information to the selected service. The app caches artwork and downloaded subtitles locally. Credentials are masked on screen and stored **unencrypted** in the user's private SQLite database. Protect the account and its backups. This product uses the TMDB API but is not endorsed or certified by TMDB.

## Controls

| Xbox | Browse | Watch |
| --- | --- | --- |
| D-pad or left stick | Navigate | Left/right seek 10 seconds, up/down adjust volume |
| A | Select | Pause, resume or select |
| B | Back | Close a menu or stop |
| X | Browse all in sections with over 20 titles, otherwise select | Subtitles |
| View | Title options | — |
| Y | Search | Audio tracks |
| LB / RB | Change page | Previous or next chapter, otherwise skip a minute |
| Menu | Settings | Playback options |

Keyboard shortcuts include arrows, Enter, Escape, Space to select, **G** to browse all, **I** for title options, `/` for search, F1 for settings and F11 for full screen. During playback use **S** for subtitles and **A** for audio. The mouse can select tiles, use the virtual keyboard and click the playback controls and timeline.

## Optional second HTPC

The Pi reads USB files directly. A second computer can stream the original files and sync watch progress through an SSH tunnel. The library API listens on loopback with a bearer token. There is no need to expose port 8787 on your LAN or router.

Install the client and mpv on the second machine and arrange SSH access to the Pi. Replace `pi-user@pi-host` with your account and hostname. Keep this command running on the second machine.

```sh
ssh -N -L 127.0.0.1:18787:127.0.0.1:8787 pi-user@pi-host
```

In another terminal on the second machine, pair once and start the client.

```sh
ssh pi-user@pi-host '~/.local/bin/simple-media-server token' | ~/.local/bin/simple-media-client remote 18787 --pair
```

For subsequent sessions, start the tunnel and run `~/.local/bin/simple-media-client remote 18787`. The client keeps a separate cache for this port. Keep your pairing token private.

When upgrading from the original single-package build, update both ends. The server reuses your existing database and watch history. Pair a remote client once more because it now stores its connection token in a private file instead of a local SQLite copy. Configure online services and subtitle preferences in the local client on the server machine. Remote playback uses that server's provider configuration and download quota.

## Troubleshooting and development

- Launch manually with `~/.local/bin/simple-media`. Add `--windowed` for desktop testing. If rendering fails, close the client and try `SLINT_BACKEND=winit-software ~/.local/bin/simple-media`.
- Check startup logs with `journalctl --user -b -u simple-media-server.service -u simple-media-client.service`. If you see a login prompt at boot, check automatic desktop login. Raspberry Pi OS Lite lacks the required desktop session.
- The default Linux data folder is `~/.local/share/simple-media`. It contains `library.sqlite` and the cache. Use a dedicated directory for any `SIMPLE_MEDIA_HOME` override. The app restricts its permissions to the current user.
- To inspect the bundled installer without installing it, run `bash install-simple-media-pi.sh --extract`. From a source checkout on Debian-based Desktop Linux, run `bash install.sh` to build locally and install. Use current stable Rust. The script installs rustup if Cargo is missing.
- With Rust, Clippy, rustfmt, Python 3, FFmpeg and native build dependencies installed, run `bash tests/check.sh` for workspace tests, separate-process API checks and an isolated installer simulation. To package a release built for `aarch64-unknown-linux-gnu`, run `bash packaging/bundle.sh`.

The client bundles [Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1) by The Inter Project Authors. The [SIL Open Font License](crates/client/ui/fonts/LICENSE.txt) is also available offline with `simple-media-client --font-license`.

The Rust app uses Slint with winit and FemtoVG or software rendering, gilrs for controllers, FFprobe for inspection and mpv with native playback controls. USB management and the automatic installer target Linux. Windows and macOS builds are unverified. Playback speed depends on mpv, the installed drivers and each file's codec and bitrate.

The ARM64 package was exercised under emulation. Native Linux playback, seeking and resume were tested with generated video. Physical Pi hardware decoding, Xbox input, USB mounts across an actual reboot and live provider credentials still need a device test.

## GitHub builds

The [independent update design and interactive Slint preview](docs/updates.md) show the proposed client and server controls. Current installations still require manual upgrades.

[Build and test](.github/workflows/build.yml) runs on pushes to main, pull requests, version tags and manual runs. Open a run and download the artifact for your platform. GitHub may ask you to sign in. Extract the downloaded ZIP first.

| Artifact | Contents |
| --- | --- |
| `simple-media-raspberry-pi-arm64` | Single-file installer with all three ARM64 programs |
| `simple-media-linux-x64` | Linux executables in a tar.gz archive and a separate SteamOS installer |
| `simple-media-macos-arm64` | Apple Silicon executables in a tar.gz archive |
| `simple-media-windows-x64` | Windows executables |

For a desktop setup, put mpv and FFmpeg (including ffprobe) on your PATH. Extract any tar.gz archive and choose the combined launcher or the separate programs. Desktop binaries are unsigned. USB management and session setup require Linux.

Pushing a version tag such as `v0.1.0` publishes both installers, archives, Windows executables and `SHA256SUMS` to [GitHub Releases](https://github.com/rayx32/SimpleMediaServer/releases) after all builds pass.
