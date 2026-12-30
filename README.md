# Simple Media

A Rust media library and native [Slint](https://slint.dev/) TV client for the Raspberry Pi 4B. The client plays original files through mpv, with no browser or transcoding. The library and player work offline once installed.

![Slint home screen showing a test movie with a saved resume point](docs/home.png)

## Install on the Pi

Use **Raspberry Pi OS 64-bit with Desktop, Bookworm or newer**. The installer needs internet access for system packages. The prebuilt installer includes the ARM64 app, so there is no Rust build on the Pi.

Download **simple-media-raspberry-pi-arm64** from the **Artifacts** section of a successful [GitHub Actions build](https://github.com/rayx32/SimpleMediaServer/actions/workflows/build.yml). Unzip it and copy `install-simple-media-pi.sh` to the Pi. Open a terminal in that folder as your regular desktop user and run this command for an unattended TV setup.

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
4. Open **Home**, select a title and choose **Play**. Press **B** to stop and return. The app remembers your position.
5. When ready, reboot the Pi to check that the library opens, the drive reconnects and **Resume** works with the controller.

Use unencrypted USB volumes with distinct filesystem UUIDs. Simple Media requests read-only mounts through UDisks2 and remembers each volume separately. An existing desktop mount keeps its original options. The desktop may independently mount drives. Stop playback and use **Unmount volume** before unplugging a drive. A missing drive keeps its library records. Removing a folder from the library discards its records and watch history, leaving the actual files alone.

## Art, descriptions and subtitles

Go to **Settings → Online services**. Choose a credential field and use the on-screen keyboard, a physical keyboard or the mouse. On the controller, press **A** to type, **Y** for Shift, **X** to delete and **Menu** to save. Use **#+=** for more symbols. Select **Done** to save or **Cancel** to discard. Saving an empty field clears that value.

![Controller keyboard for the TMDB credential](docs/keyboard.png)

- Enter your [TMDB API key or read token](https://www.themoviedb.org/settings/api) and select **Test TMDB connection**. Movie filenames such as `Signal Ridge (2025).mkv` help matching. To correct a result, use **Details → Find artwork and synopsis**. Local artwork can also come from a matching JPG, `poster.jpg` or `folder.jpg`.
- Enter an [OpenSubtitles API key](https://www.opensubtitles.com/en/consumers) and optionally your username and password. Set **Subtitle language** and select **Test OpenSubtitles**.
- During playback press **X** or **S**, select **Find online**, then choose a release. The player loads the downloaded subtitle immediately. The same menu adjusts timing and selects embedded tracks. **Auto-download a single match** is optional.

Provider searches send title information to the selected service. The app caches artwork and downloaded subtitles locally. Credentials are masked on screen and stored **unencrypted** in the user's private SQLite database. Protect the account and its backups. This product uses the TMDB API but is not endorsed or certified by TMDB.

## Controls

| Xbox | Browse | Watch |
| --- | --- | --- |
| D-pad or left stick | Navigate | Left/right seek 10 seconds, up/down adjust volume |
| A | Select | Pause, resume or select |
| B | Back | Close a menu or stop |
| X | Quick play | Subtitles |
| Y | Search | Audio tracks |
| LB / RB | Change page | Previous or next chapter, otherwise skip a minute |
| Menu | Settings | Playback options |

Keyboard shortcuts include arrows, Enter, Escape, Space for play, `/` for search, F1 for settings and F11 for full screen. During playback use **S** for subtitles and **A** for audio. The mouse can select tiles, use the virtual keyboard and click the playback controls and timeline.

## Optional second HTPC

The Pi reads USB files directly. A second computer can stream the original files and sync watch progress through an SSH tunnel. The library API listens on loopback with a bearer token. There is no need to expose port 8787 on your LAN or router.

Install the app on the second machine and arrange SSH access to the Pi. Replace `pi-user@pi-host` with your account and hostname. Keep this command running on the second machine.

```sh
ssh -N -L 127.0.0.1:18787:127.0.0.1:8787 pi-user@pi-host
```

In another terminal on the second machine, pair once and start the client.

```sh
ssh pi-user@pi-host '~/.local/bin/simple-media token' | ~/.local/bin/simple-media remote 18787 --pair
```

For subsequent sessions, start the tunnel and run `~/.local/bin/simple-media remote 18787`. The client keeps a separate cache for this port. Keep your pairing token private.

## Troubleshooting and development

- Launch manually with `~/.local/bin/simple-media`. Add `--windowed` for desktop testing. If rendering fails, close the client and try `SLINT_BACKEND=winit-software ~/.local/bin/simple-media`.
- Check startup logs with `journalctl --user -b -u simple-media-server.service -u simple-media-client.service`. If you see a login prompt at boot, check automatic desktop login. Raspberry Pi OS Lite lacks the required desktop session.
- The default Linux data folder is `~/.local/share/simple-media`. It contains `library.sqlite` and the cache. Use a dedicated directory for any `SIMPLE_MEDIA_HOME` override. The app restricts its permissions to the current user.
- To inspect the bundled installer without installing it, run `bash install-simple-media-pi.sh --extract`. From a source checkout on Debian-based Desktop Linux, run `bash install.sh` to build locally and install. Use current stable Rust. The script installs rustup if Cargo is missing.
- With Rust, Clippy, rustfmt, Python 3, FFmpeg and native build dependencies installed, run `bash tests/check.sh`. To package a release built for `aarch64-unknown-linux-gnu`, run `bash packaging/bundle.sh`.

The Rust app uses Slint with winit and FemtoVG or software rendering, gilrs for controllers, FFprobe for inspection and mpv with native playback controls. USB management and the automatic installer target Linux. Windows and macOS builds are unverified. TV files are listed individually. Automatic online artwork matching focuses on movies. Playback speed depends on mpv, the installed drivers and each file's codec and bitrate.

The ARM64 package was exercised under emulation. Native Linux playback, seeking and resume were tested with generated video. Physical Pi hardware decoding, Xbox input, USB mounts across an actual reboot and live provider credentials still need a device test.

## GitHub builds

[Build and test](.github/workflows/build.yml) runs on pushes to main, pull requests, version tags and manual runs. Open a run and download the artifact for your platform. GitHub may ask you to sign in. Extract the downloaded ZIP first.

| Artifact | Contents |
| --- | --- |
| `simple-media-raspberry-pi-arm64` | Single-file installer with the ARM64 binary |
| `simple-media-linux-x64` | Linux executable in a tar.gz archive |
| `simple-media-macos-arm64` | Apple Silicon executable in a tar.gz archive |
| `simple-media-windows-x64` | Windows executable |

For a desktop binary, put mpv and FFmpeg (including ffprobe) on your PATH. Extract any tar.gz archive and run the executable. Each binary includes both server and client modes. Desktop binaries are unsigned. USB management and session setup require Linux.

Pushing a version tag such as `v0.1.0` publishes all four files and `SHA256SUMS` to [GitHub Releases](https://github.com/rayx32/SimpleMediaServer/releases) after all builds pass.
