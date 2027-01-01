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

The server needs FFprobe for media inspection and UDisks2 for Linux USB management. It runs without mpv, Slint, a window system or a controller. The client uses mpv for playback.

## Desktop playback

On **Linux x86-64**, download `simple-media-linux-x64.AppImage` from [GitHub Releases](https://github.com/rayx32/SimpleMediaServer/releases). It contains the combined launcher, mpv and FFprobe. Run it as your regular desktop user.

```sh
chmod +x simple-media-linux-x64.AppImage
./simple-media-linux-x64.AppImage
```

If FUSE is unavailable, run `./simple-media-linux-x64.AppImage --appimage-extract-and-run`. Add `--windowed` for a window or `remote PORT` to use a paired library. Replacing the AppImage keeps your settings and library.

For the **separate executables**, extract any tar.gz archive and start the combined launcher or the standalone client. Install FFmpeg with `ffprobe` on the server's PATH. If the client cannot find mpv when you play a title, select **Install and play**. Setup needs internet access. Wait to start that title automatically, or select **Keep browsing** to finish setup in the background.

| Desktop | How playback setup works |
| --- | --- |
| Linux tarball | Requests administrator approval through `pkexec` to install the distribution's mpv with APT, DNF, pacman or Zypper. |
| Windows x64 with `tar.exe` | Downloads the full x64 build from [mpv releases](https://github.com/mpv-player/mpv/releases) for this user. |
| Apple Silicon with macOS 15 or newer | Downloads the Apple Silicon app bundle from the same release for this user. |

Windows and macOS verify the archive's SHA-256 before extraction and test the player before saving it under `tools/mpv` in the Simple Media data folder. No PATH change is needed. The client reuses an available player, including `~/.local/bin/mpv` on Linux and Homebrew or `/Applications/mpv.app` on macOS. To use a specific player, set `SIMPLE_MEDIA_MPV` to its full path. This takes precedence even in the AppImage. A broken override must be fixed or unset before automatic setup can run.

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

**Automatic desktop login gives anyone with physical access to the Pi access to this account.** Consider a dedicated media account. Omit `--autologin` to leave the current login policy unchanged. The script requests sudo for packages and the optional Raspberry Pi login change. Run it again to refresh system dependencies and desktop integration.

The app opens full screen. At each desktop sign-in the session helper starts the library service, tries the drives you selected and checks **Settings → Start client on boot**. This defaults to **On**. Turn it off to leave the desktop visible while the library keeps running. Open **Simple Media** from the applications menu to turn it back on. This switch leaves the OS login policy unchanged. To disable automatic login, use the [Raspberry Pi OS configuration tool](https://www.raspberrypi.com/documentation/computers/configuration.html).

![Settings showing Start client on boot and Check for updates](docs/settings.png)

### Check acceleration on a Pi 4B

The client detects the board automatically. Slint requests OpenGL ES for the interface. For both local and paired playback, mpv selects a decoder and output based on the video and desktop session.

During playback, press **Menu** on the controller or **F1** on the keyboard. Check the resolution, active decoder, video output and dropped frames. Where available, the menu also shows the video frame rate and display refresh rate.

| Video | Decoder | Video output |
| --- | --- | --- |
| 4K HEVC on supported Wayland systems | `drm` | `dmabuf-wayland` |
| Other HEVC, including 1080p and 4K compatibility playback | `drm-copy` | `gpu` |
| H.264 | `v4l2m2m-copy` | `gpu` |

**4K HEVC** uses [mpv's Wayland DMA-BUF output](https://mpv.io/manual/stable/#video-output-drivers-dmabuf-wayland) when available. This lets the compositor use decoded frames directly and avoids copying large frames through system memory for an OpenGL upload. Cropped widescreen titles such as 3840×1600 qualify too. The app keeps the original resolution and frame rate.

Direct output needs Wayland, mpv 0.36 or newer with `dmabuf-wayland`, and compositor support for the decoded buffer format. Older mpv versions use OpenGL to keep menus and subtitles visible. X11 uses OpenGL as well. If direct output fails to start, the client retries once with `drm-copy` at the original start or resume position.

If the picture briefly blacks out on a high refresh rate display, keep **4K HEVC output** on **Automatic** and try **Settings → Playback & controls → App refresh rate → Limit to 60 Hz**. The setting carries over if you enabled the 4K limit in v0.2.4. Press **Menu / F1** during a 4K HEVC video to check the display rate. On a 1080p 120 Hz desktop, look for 60 or 59.94 Hz with `drm` and `dmabuf-wayland`.

The limit stays active across browsing and all playback, including paired libraries. It requires one display and a Wayland compositor supporting wlr output management. If the desktop runs above 60 Hz and a matching mode is available at the current resolution, the client switches once when it starts or you enable the setting. Choose **Desktop rate** or quit the client to restore the previous refresh rate. The client leaves manual mode changes and reconnected displays alone. It does not edit your desktop configuration.

On a Pi 4B, **pause 4K video to show the bottom controls**. Seek and volume shortcuts still work while the video plays. Opening a full playback menu pauses the video. Closing it resumes playback only if the menu paused it. If the controller disconnected or you paused manually, select Play to continue.

![Pi playback settings with automatic output and the temporary 60 Hz limit enabled](docs/pi-refresh.png)

If the picture is blank or colours look wrong, stop playback and switch **Settings → Playback & controls → 4K HEVC output** to **Compatibility**. The switch appears on Pi 4B Wayland clients. Choose **Automatic** to try direct output again.

If the menu shows **Software decoding**, check the installed mpv and FFmpeg packages on the client. Use Raspberry Pi OS packages with Pi video support. The available decoders also depend on the file's resolution and profile. The [mpv manual](https://mpv.io/manual/stable/#options-hwdec) describes these modes and fallback behavior.

For a client launched at sign-in, run these commands on the Pi after testing a video.

```sh
journalctl --user -b -u simple-media-client.service | grep -E 'Slint OpenGL|mpv requested|direct 4K|App refresh|desktop refresh'
mpv --no-config --hwdec=help | grep -E 'v4l2m2m-copy|drm'
mpv --no-config --vo=help | grep dmabuf-wayland
```

Look for **V3D** in the Slint renderer line. **llvmpipe** and **softpipe** indicate CPU rendering. Check for a `SLINT_BACKEND=winit-software` override if the interface is slow. The mpv journal entry records the requested and active decoders. The last two commands check the installed mpv build for the relevant decoders and video output.

## Play a movie

1. Plug in your Xbox controller over USB, or pair it once in the desktop Bluetooth settings if supported. Connect your movie drive to the Pi.
2. Open **Settings → USB drives** and select the volume. Enable **Mount at startup**. Choose **Mount now** if needed, then **Add a folder from this drive**.
3. Browse to your movie directory, choose **Use this folder → Movies** and wait for the scan. Repeat for other folders. **Settings → Libraries → Add folder** also accepts a typed path.
4. On **Home**, select a movie or open a show and select an episode. Press **B** to stop and return. The app remembers your position.
5. When ready, reboot the Pi to check that the library opens, the drive reconnects and **Resume** works with the controller.

Use unencrypted USB volumes with distinct filesystem UUIDs. Simple Media requests read-only mounts through UDisks2 and remembers each volume separately. An existing desktop mount keeps its original options. The desktop may independently mount drives. Stop playback and use **Unmount volume** before unplugging a drive. A missing drive keeps its library records. Removing a folder from the library discards its records and watch history, leaving the actual files alone.

## Browse shows and movies

After you add a folder or choose **Scan for changes**, Home and **Settings → Libraries** show scan progress. The local client shows the folder and current file. The counts include unchanged videos checked, new files added and the shows and movies available to browse. Shows appear in batches while the scan runs. Online TV guides and artwork can take longer.

Open **Settings → Libraries** to see the last scan result and any folder warnings. Select a TV folder to see the series found and how many have guides. Scans check all registered folders. If you removed a library, choose **Add folder → Use this folder → TV shows** to register it again.

Home stacks **Recently Played**, **Movies** and **TV** below the selected title’s backdrop, synopsis and metadata. The next row peeks out below the current one. Press Up or Down, scroll the mouse wheel or click a partially visible row to bring it into view. Press Left or Right to browse titles. Empty rows are skipped and each row remembers your selection.

Recently Played shows the last episode you played for each series alongside your movies, newest first. A library scan does not count as playback.

Each section previews up to 20 titles. For a larger collection, select **Browse all** beside the row heading, press **X** on the Xbox controller or press **G** on the keyboard. The full grid shows 12 titles per page. Use **LB / RB**, **Page Up / Page Down** or the arrow buttons to change pages. Search always includes the full library.

Select a movie to play or resume it. A show opens directly to the most recently played season and episode, even after a completed episode. With no history it opens on Season 1, or the first available season. Use Left and Right to change seasons. Select the season name to choose from a list. On a controller, move up from the first episode to reach the selector. **B**, **Escape** or the Back button returns to your previous selection.

Open title options with the Xbox **View** button, the **I** key, a right-click on a card or the **•••** button. Options include the synopsis and actions for the selected movie, show or episode.

For movies with bonus videos, Home shows the extra count. Choose **Options → Extras** to browse them. Each clip has its own resume point and watched status. Playing a clip leaves the main movie’s progress and Recently Played entry alone.

Keep the movie and its bonus folders together, for example `Orbit (2025)/Orbit.mkv` and `Orbit (2025)/Featurettes/Building the ship.mkv`. The scanner also recognises folders such as `Extras`, `Bonus Features`, `Deleted Scenes`, `Behind the Scenes`, `Interviews` and `Trailers`, and filename tags such as `Orbit-trailer.mp4`. If several films share a folder, use the main filename with a tag or give each film its own folder. Files without a clear owner remain available individually. Samples with no detected video stream are omitted.

With TMDB enabled, extras use the movie’s artwork. The server checks [TMDB’s video list](https://developer.themoviedb.org/reference/movie-videos) for the matched movie and uses the video type when a local title matches uniquely. Only local clips appear in Extras. Folder and filename labels work offline too.

Choose **TV shows** when adding a TV folder. For example, a path like `Orbit (2025)/Season 1/Orbit.S01E03.mkv` identifies the series, season and episode. Numbered videos with title hints can also match a guide entry. A pilot numbered 00 triggers a DVD-order lookup when available. Featurettes and deleted scenes appear under **Extras**. A double episode in a single video has one play target.

In a TV box set, videos in nested **Crossovers**, **Movies** and **Shorts** folders appear in **Extras**. Some sets bundle a separate series in later season folders, with episode numbers starting over. The scanner checks the series name, folder season and episode title against the cached guide before placing those copies in **Extras**. Each file keeps its own playback history.

Movies and TV shows share the same title matching rules. Simple Media tolerates small spelling errors and can retry a shorter search, then checks the results against the full title. It checks release or premiere years when known and keeps numbered sequels separate. A movie folder can fill in words missing from the filename. For TV, a matching series name before an episode tag such as `S01E03` can help identify an abbreviated show folder. If the results are too close to call, use **Options → Identify series** or **Options → Find artwork and synopsis**.

One TMDB key supplies movie and TV metadata, including [series](https://developer.themoviedb.org/reference/tv-series-details), [episode guides](https://developer.themoviedb.org/reference/tv-season-details) and artwork. The server can verify alternative titles, ignore DVD box set labels and recognise filenames such as `Orbit Season 01 Episode 01 & 02 - First Light.mkv`. When TMDB already lists a double-length video as one episode, the next episode stays separate.

Guides and artwork are cached locally. Without a key, you can still browse local files and previously cached guides. The server keeps older [TVmaze](https://www.tvmaze.com/api) guides ([CC BY-SA](https://creativecommons.org/licenses/by-sa/4.0/)) until it finds a confident TMDB match and downloads a complete guide. It uses the previous title and premiere year for the lookup. Automatic updates preserve manual episode corrections. To disable automatic TV lookups, turn off **Settings → Online services → TV guides and artwork from TMDB**.

If a series is misidentified, select **Options → Identify series**. For an unmatched or incorrectly numbered episode, select **Options → Choose correct episode** in the episode list. Movie titles can also be edited in the title options. These changes affect the library only. The server never renames the original videos.

## Art, descriptions and subtitles

During playback, press **X** on the controller, press **S** on the keyboard or click **Subtitles**. Select an **Embedded** track from the video, a **File** track from the library or **Subtitles off**. A check mark shows the active choice. You can adjust timing in the same menu.

- For `Orbit.S01E03.mkv`, try `Orbit.S01E03.srt` or `Orbit.S01E03.en.forced.ass`. The server looks beside the video and in `Subs` or `Subtitles` folders inside or alongside the video folder, within the library. It checks for SRT, ASS, SSA, WebVTT and MicroDVD SUB files up to 8 MiB when playback starts. Paired clients can select these files too.
- For a different filename or location, choose **Browse subtitle files…**. This opens the video folder for local playback or your home folder on a paired client. Use **Parent folder** to move up and **LB / RB**, **Page Up / Page Down** or the mouse wheel to browse long lists.

### Optional online services

Go to **Settings → Online services** and open a credential field. Press **Ctrl+V** (**Command+V** on macOS) to paste from the client device's clipboard. The field stays masked by default. Press **Enter** or select **Done** to save. Select **Cancel** to discard. Saving an empty field clears that value.

On the controller, press **A** to type, **Y** for Shift, **X** to delete and **Menu** to save. Use **#+=** for more symbols.

![Controller keyboard for the TMDB credential](docs/keyboard.png)

- Enter your [TMDB API key or read token](https://www.themoviedb.org/settings/api) and select **Test TMDB connection**. Movie filenames such as `Signal Ridge (2025).mkv` help matching. To correct a result, use **Options → Find artwork and synopsis**. Local artwork can also come from a matching JPG, `poster.jpg` or `folder.jpg`.
- Simple Media removes release tags and checks both the display and original titles from TMDB.
- Enter an [OpenSubtitles API key](https://www.opensubtitles.com/en/consumers) and optionally your username and password. Set **Subtitle language** and select **Test OpenSubtitles**.
- In the subtitle menu, select **Find online** and choose a release. The player loads the downloaded subtitle immediately. **Auto-download a single match** runs only when there are no embedded tracks, matching files or cached downloads.

Provider searches send title information to the selected service. The app caches artwork and downloaded subtitles locally. Credentials are masked on screen and stored **unencrypted** in the user's private SQLite database. Protect the account and its backups. This product uses the TMDB API but is not endorsed or certified by TMDB.

## Controls

| Xbox | Browse | Watch |
| --- | --- | --- |
| D-pad or left stick | Navigate | Left/right seek 10 seconds or move between icons when paused. Up/down adjust volume |
| A | Select | Pause, resume or select |
| B | Back | Close a menu or stop |
| X | Browse all in sections with over 20 titles, otherwise select | Subtitles |
| View | Title options | — |
| Y | Search | Audio tracks |
| LB / RB | Change page | Previous or next chapter, otherwise skip a minute |
| Menu | Settings | Playback options |

Keyboard shortcuts include arrows, Enter, Escape, Space to select, **G** to browse all, **I** for title options, `/` for search, F1 for settings and F11 for full screen. During playback use **Space** to pause or play, **S** for subtitles and **A** for audio.

Pause with a click on the video, Space or the controller's select button. Move left or right between the icons and select with Enter or the controller. The **•••** menu includes **Subtitles** and **Audio**. With a mouse, click any icon, the timeline or the volume slider.

![Paused playback with play, ten-second skips, volume, stop, full screen and more options](docs/playback-controls.png)

## Optional second HTPC

The Pi reads USB files directly. A second computer can stream the original files and sync watch progress through an SSH tunnel. The library API listens on loopback with a bearer token. There is no need to expose port 8787 on your LAN or router.

Install the client on the second machine using the [desktop playback instructions](#desktop-playback) and arrange SSH access to the Pi. Replace `pi-user@pi-host` with your account and hostname. Keep this command running on the second machine.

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

The Rust app uses Slint with winit and FemtoVG or software rendering, gilrs for controllers, FFprobe for inspection and mpv with native playback controls. USB management and session setup target Linux. Windows and macOS playback still needs native device testing. Playback speed depends on mpv, the installed drivers and each file's codec and bitrate.

The ARM64 package was exercised under emulation. Native Linux playback, seeking and resume were tested with generated video. Physical Pi hardware decoding, Xbox input, USB mounts across an actual reboot and live provider credentials still need a device test.

## GitHub builds

Open **Settings → Check for updates** to compare the running version with the [latest stable GitHub release](https://github.com/rayx32/SimpleMediaServer/releases/latest). This is a manual check. When an update is available, review the version, size and affected programs. **Not now** or Back leaves everything as it is. **Download and install** starts a background download for that release.

Keep Simple Media open. You can return to your library, play a video and revisit the same Settings row for progress. Installation waits for playback on this device to finish. A local installation updates the Simple Media programs in the same folder. A paired player updates only its own executable. The remote server is never changed. Each program picks up its update on the next launch. On a Pi, the running server keeps serving other viewers until its next restart or reboot.

The updater checks the package size and GitHub-provided SHA-256 digest, then tests the version of each new program before replacing files. This relies on the GitHub release account and HTTPS. Releases are unsigned. The Pi updater extracts only the binaries and never runs the downloaded installer. Library data, pairing, settings, startup files and system packages are left alone. Use the installer for new dependencies or service changes. Cargo builds, read-only installations and unsupported platforms require a manual upgrade.

The [independent update design and interactive Slint preview](docs/updates.md) describe possible future scheduling and separate controls for each program.

[Build and test](.github/workflows/build.yml) runs on pushes to main, pull requests, version tags and manual runs. Open a run and download the artifact for your platform. GitHub may ask you to sign in. Extract the downloaded ZIP first.

| Artifact | Contents |
| --- | --- |
| `simple-media-raspberry-pi-arm64` | Single-file installer with all three ARM64 programs |
| `simple-media-linux-x64` | AppImage with mpv and FFprobe, Linux executables in a tar.gz archive and a separate SteamOS installer |
| `simple-media-macos-arm64` | Apple Silicon executables for macOS 15 or newer in a tar.gz archive |
| `simple-media-windows-x64` | Windows executables |

Desktop binaries are unsigned. To build the AppImage on Ubuntu 22.04 x86-64, install `mpv`, `ffmpeg`, `curl` and `desktop-file-utils` alongside the native build dependencies. Run `cargo build --locked --release -p simple-media`, `bash packaging/bundle-appimage.sh` and `bash tests/appimage.sh dist/simple-media-linux-x64.AppImage`. The packaging script downloads checksum-pinned linuxdeploy and AppImage runtime builds.

Version tags and manual workflow runs check [the latest stable mpv release](https://github.com/mpv-player/mpv/releases/latest) once. Windows and macOS embed the selected download URLs and checksums. Both runners test installation in temporary directories. Missing builds, bad checksums or a failed launch stop publication. Local and ordinary branch builds use [the checked-in versions and checksums](crates/client/mpv.json). Existing players stay in place. Linux uses distribution packages, including the build runner's mpv and FFprobe in the AppImage.

Before tagging, set the workspace version in `Cargo.toml` and refresh `Cargo.lock`. The updater expects a stable tag like `v0.2.0` and checks that each downloaded program reports the matching version, in this example `0.2.0`. Pushing the tag publishes both installers, the AppImage, archives, Windows executables and `SHA256SUMS` to [GitHub Releases](https://github.com/rayx32/SimpleMediaServer/releases) after all builds pass.

Keep [release notes](docs/releases) in a Markdown file named after each tag, such as [v0.2.0.md](docs/releases/v0.2.0.md). Include highlights, download guidance and upgrade instructions. The workflow adds the actual mpv versions and a comparison with the previous release. If the file is missing, it uses the annotated tag message or lists commits since the previous tag.
