# SimpleMediaServer

> This is the original proposal. The [current architecture and setup guide](README.md#server-and-client) covers the separate server and client crates, shared API and combined launcher.

The [update design and Slint preview](docs/updates.md) cover independent client and server releases, approval prompts and safe restarts.

**Proposed first deployment · Raspberry Pi 4B, USB movie drives, Xbox controller and HDMI TV**

Run the Rust library service and full-screen HTPC together on the Pi. The Pi should feel like a dedicated movie player. Power it on, pick up the controller, choose a movie and press A. The local library, playback, cached artwork, downloaded subtitles and watch history must work with the network unplugged.

Keep both apps portable to Windows, macOS and Linux. A second HTPC can connect over the home network when LAN access is enabled. No transcoding, cloud login or separate server machine is needed.

**First milestone.** Reboot the Pi into the library, mount a selected drive, play a demanding movie, add subtitles while it plays, stop and resume after another reboot. Do this with only the Xbox controller.

## What runs where

```text
                         Raspberry Pi 4B

Xbox controller ──► SDL3 ──► Rust + Slint HTPC ◄──► Player ──► HDMI TV
                                    ▲                 ▲
                       local socket │                 │ original file
                                    ▼                 │
TMDB / OpenSubtitles ◄──► Library service ◄────── USB drives
                             │       │                ▲
                             ▼       └──► UDisks2 ────┘
                       SQLite + cache

Optional second HTPC ◄── HTTPS API and byte ranges ──► Library service
```

Use one Cargo workspace with three crates.

| Crate | Responsibility | Main dependencies |
| --- | --- | --- |
| `server` | Drives, scan jobs, catalogue, metadata, subtitles, watch history and optional streaming | [Axum and Tokio](https://docs.rs/axum/latest/axum/), SQLx, SQLite, reqwest, ffprobe, zbus on Linux |
| `htpc` | Controller navigation, overlays, playback and recovery | [Slint with Winit](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backend_winit/), [SDL3 Gamepad](https://wiki.libsdl.org/SDL3/CategoryGamepad), mpv |
| `protocol` | Versioned request and response types, opaque IDs and playback timestamps | Serde |

**Two paths to the same movie.** On the Pi, use a private Unix socket for control and progress. The service resolves an item ID to a verified local file which the player opens directly. Remote devices get a scoped HTTPS stream. Neither path passes decoded frames through the Rust UI. Keep OS-specific startup, drive management and playback behind adapters.

## From power-on to the first frame

1. Provision the Pi once with 64-bit Raspberry Pi OS, a dedicated non-admin media account, the graphical session and packaged dependencies. Use USB for the first controller connection. A compatible Bluetooth Xbox controller can be paired during setup. Avoid relying on an interactive login, keyring prompt or Wi-Fi on later boots.
2. Set up [desktop auto-login and labwc autostart](https://www.raspberrypi.com/tutorials/how-to-use-a-raspberry-pi-in-kiosk-mode/). Launch a dedicated full-screen session with no desktop panels or competing device pop-ups. Start the service and client under the media account. Have the session pass the display environment to the user service manager before launching the UI. Supervise both with restart-on-failure and backoff.
3. Open the local database immediately. Render the last saved library with a **Checking drives** indicator. In parallel, enumerate storage and gamepads. If the service is still starting, show a connecting screen and retry. Never block Home on a full scan, Internet connection, controller or missing drive.
4. After mounting, enable playback for verified items immediately. Scan changes in the background. For an empty library, focus **Add folder**. With no controller connected, display **Connect your controller** and accept hot-plugging.
5. Provide a confirmed **Restart** or **Shut down** action through the OS session manager. Save progress, close the player and flush the database first. Keep a maintenance exit available to the owner.

## Xbox controller contract

Every screen has a visible selection and an exit. Preserve the selected item and scroll position across menus and playback. Provide a controller-operated on-screen keyboard for search, correcting a title, entering provider settings and pairing remote clients. A physical keyboard or mouse is unnecessary after provisioning.

| Input | Library and settings | Playback |
| --- | --- | --- |
| D-pad or left stick | Move focus | Left/right seek 10 seconds, up/down reveal controls |
| A | Open, confirm or activate the focused action | Play/pause or confirm a menu selection |
| B | Back or cancel | Close overlay first, otherwise stop and return to the same movie |
| X | Browse all in Home sections with more than 20 titles, otherwise select | Open subtitles, including online search and timing |
| View | Open title options | — |
| Y | Search | Open audio track selection |
| LB / RB | Page through posters | Previous / next chapter, or skip 60 seconds without chapters |
| Menu | Open settings, including Libraries, Drives and Power | Open playback options |

All shortcuts have a visible menu equivalent. Apply a stick dead zone, repeat delay and single-press confirmation. In a menu, consume inputs there before dispatching playback actions. On disconnect, pause and keep the movie loaded. On reconnect restore focus and wait for A.

Pump [SDL events on the main thread](https://wiki.libsdl.org/SDL3/SDL_PumpEvents) alongside Slint. The HTPC owns input even when mpv has its own window. Enable [background gamepad events](https://wiki.libsdl.org/SDL3/SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS) before SDL initialisation and route them only when the client or its player is active. Keep the event loop alive during playback and prevent duplicate player bindings. Verify this handoff with a physical Xbox controller.

## Living-room experience

- **Home** shows artwork and a synopsis for the selected title. Up and Down switch between Recently Played, Movies and TV. Show up to 20 titles per section, with a Browse all button for larger collections. The full grid pages through 12 titles at a time. Keep separate focus positions on Home, in the grid and in the episode list.
- **Shows** open at the last played episode and season. Start on Season 1 when available and no history exists. Left and Right switch seasons. The season picker also lists specials and extras.
- **Movies** play or resume on selection. Title options include metadata corrections, the synopsis and playback from the beginning.
- **Playback** uses a full-screen player with a controller-operated overlay. Show the seek bar, elapsed and remaining time, audio and subtitle choices. Hide controls after inactivity. Keep open menus visible until the viewer dismisses them.
- **Failures** keep the last good position. Distinguish an offline server, unavailable drive, rejected device and decoder failure. Offer Retry and Back. Never mark an interrupted stream as watched.

### Pi playback decisions

Start with mpv behind a small `Player` interface for play, pause, seek, tracks, subtitle attachment, overlay updates and events. Use [local JSON IPC](https://mpv.io/manual/stable/#json-ipc) over a private Unix socket on macOS/Linux or a user-restricted named pipe on Windows. Let mpv own video output. Render controller menus through its [`osd-overlay` command](https://mpv.io/manual/stable/#command-interface), escaping provider text. Test focus restoration on exit.

Use a 1080p browsing interface with bounded thumbnail memory. The [Pi 4B lists hardware decoding for H.264 up to 1080p60 and HEVC up to 4K60](https://www.raspberrypi.com/products/raspberry-pi-4-model-b/specifications/). Actual results depend on the file, player build, drivers and display. Verify active hardware decoding and dropped frames with subtitles and overlays enabled. Avoid copying decoded frames into the UI. Flag unsupported combinations such as demanding AV1 files and offer an alternative file if one exists.

Before committing to mpv on the Pi, compare it with [Raspberry Pi OS's hardware-accelerated VLC](https://www.raspberrypi.com/documentation/computers/os.html#play-audio-and-video). If mpv struggles where VLC succeeds, use a Pi-specific LibVLC adapter. Validate its overlay path and [live subtitle API](https://videolan.videolan.me/vlc-3.0/libvlc__media__player_8h_source.html) in the same trial. Keep the desktop adapter independent.

## Drive and folder setup

**Settings → Libraries → Add folder** opens the Pi's own storage browser. Show drive label, capacity, connection status and a short identifier to distinguish similar drives. Pick a drive, mount it if needed, navigate with the D-pad, choose **Use this folder**, set Movies or TV Shows and confirm **Save and scan**. Offer multiple folders and drives, rescan, change folder and remove from library. Removing a folder leaves the files untouched. Reject duplicate or overlapping roots and warn when a folder is unreadable.

**Settings → Drives** offers **Mount now**, **Mount at startup**, **Retry** and **Safely eject**. Show the startup toggle when adding a folder too. It applies once per volume, even when several folders use it. Example selections might be `Cinema / Movies` and `Cinema / Documentaries` on one USB disk and `Archive / TV` on another.

- Identify a filesystem by UUID and save folder paths relative to its root. Never rely on USB port, device name, label alone or mount path. If IDs are missing or duplicated, require manual confirmation before linking a drive.
- For the Pi, have one storage manager own automatic mounts. Disable competing desktop automount and use [UDisks2 over D-Bus](https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Filesystem.html) under the local seat's permissions. Enumerate already connected volumes at sign-in and subscribe to later arrivals. Request a read-only mount for an opted-in, eligible USB data volume and validate the returned mount and permissions. Reuse existing mounts where appropriate. Show externally managed volumes as such.
- Provision any necessary OS permissions once, restricted to media operations on eligible removable data volumes. No root UI, remote mount endpoint, arbitrary mount options, shell commands or automatic edits to system mount files. Exclude boot and system partitions. Support ordinary unencrypted drives first. On other OSes use their own volume APIs and expose only supported actions.
- If a disk is absent, show **Offline** and keep its library intact. Retry on reconnect if opted in. If unexpectedly removed during playback, retain the latest progress and return to the title. For safe eject, check all volumes on the physical drive, close active streams with confirmation, stop scans and confirm successful unmount before reporting it safe to unplug. Suppress remount until reinserted or explicitly requested.
- Use separately powered enclosures or a powered USB 3 hub for multiple disks. [The Pi 4B shares a 1.2 A budget across its USB ports](https://www.raspberrypi.com/documentation/computers/raspberry-pi.html#power-supply). Test cold boot with the drives spinning up together.

## Catalogue and storage

Persist the UI's library selections in SQLite. Keep the database and a size-limited artwork and subtitle cache on the system disk, separate from removable movies. [SQLite WAL requires local shared memory](https://www.sqlite.org/wal.html). Scanning never writes to the media folders.

1. Scan on startup, on a timer and on manual request. Compare relative path, size and modification time. Skip unchanged files and wait for new copies to settle.
2. Run [ffprobe](https://ffmpeg.org/ffprobe.html) on new or changed files for duration, container, resolution, codecs and tracks. Start with one worker, a timeout and a bounded queue. Commit in short transactions. Let playback take priority over scanning.
3. Parse names such as `Movies/Orbit (2024)/Orbit (2024).mkv` and `TV/Harbour/Season 01/Harbour S01E03.mkv`. Use local `poster.jpg` artwork and matching subtitles such as `Harbour S01E03.en.srt`. Fall back to a filename and placeholder so unmatched files stay playable.
4. Mark missing files unavailable only after a successful scan of a verified root. A disconnected volume must preserve the catalogue and history. Allow manual relinking for ambiguous moves.

| SQLite table | Important fields |
| --- | --- |
| `volumes` | id, filesystem_uuid, label, mount_on_startup, last_seen |
| `roots` | id, volume_id, relative_path, library_kind, last_successful_scan |
| `items` | id, kind, parent_id, title, year, season_number, episode_number, provider_id, match_locked, synopsis, artwork_id, added_at |
| `files` | id, item_id, root_id, relative_path, size, mtime, duration_ms, probe_json, available |
| `assets` | id, item_id, file_id, kind, language, source, provider_ref, cache_key or root_id + relative_path, delay_ms |
| `progress` | item_id, position_ms, watched, updated_at, active_session_id, last_sequence |
| `devices` | id, name, token_digest, revoked_at |

Use a series → season → episode hierarchy. Movies and episodes own playable files. Key history by item so replacing a file can preserve progress. Index child ordering, recent additions and last activity. Start with one shared household history and one default file per playable item.

## Artwork, descriptions and subtitles

Keep all provider calls in the service. Configure keys and language preferences in **Settings → Online services** or provision them at install time. Mask secrets, store them in protected service storage and never return them in the catalogue. Explain which title and release information leaves the Pi. Only send the lookup data needed by each provider. Never upload movies or full storage paths.

**Artwork and synopsis.** Display the local entry immediately. Queue [TMDB searches](https://developer.themoviedb.org/docs/search-and-query-for-details) using the title, year and media type. Fetch the synopsis, genre, release year, cast and [sized posters and backdrops](https://developer.themoviedb.org/docs/image-basics) for confident matches. Prefer explicit local art and manual corrections. Show **Fix match** for ambiguous titles, let the user select a result, then lock that ID across rescans. Include TMDB's [required attribution](https://developer.themoviedb.org/docs/faq) in About. Limit background concurrency, respect provider limits and retry later on failures.

**Subtitles while watching**

1. Start playback immediately with embedded and local tracks available. X opens a list with Off, local tracks, cached downloads, **Find online** and **Adjust timing**. Preserve playback beneath the menu.
2. On request, search [OpenSubtitles](https://blog.opensubtitles.com/opensubtitles/how-to-build-a-movie-subtitle-finder-cli-with-python-and-the-opensubtitles-api) for the preferred language and release. Rank file matches first, then provider title ID, year and episode. Show the language, release and hearing-impaired flag. Optional automatic fetching after playback starts should require opt-in and a strong match.
3. Download only the selected result, respecting quotas. Validate the response and size, accept plain SRT first and cache it by file version, language and provider file ID. Use generated cache paths. Do not pass arbitrary URLs to the player.
4. Verify the original session and file are still active before attaching the track. For local mpv, issue [`sub-add` with `select`](https://mpv.io/manual/stable/#command-interface) for the cached file. For a remote client, authorize just that asset for the current stream. Keep the position and paused/playing state. Remember per-file timing corrections. Ignore stale results after stop, skip or a newer selection.
5. Offline, quota exhausted or no good match leaves existing tracks and playback intact. Offer another result or Retry without restarting the movie.

## Playback contract

Expose the same versioned operations over the local socket and the optional LAN API, except where marked local. Register local administration routes only on the private socket. Verify the caller's OS identity. Only the service resolves storage paths.

| Request | Behaviour |
| --- | --- |
| `GET /v1/home` | Return short rows of cards, including progress and poster IDs. |
| `GET /v1/items?parent=…&cursor=…` | Page through a library, seasons or episodes. Allow a search query. |
| `GET /v1/items/{id}` | Return details, track metadata and current resume state. |
| `GET /v1/assets/{id}` | Return a cached poster or authorized subtitle file. |
| `POST /v1/playbacks` | Select an item and resume mode. Return a session ID, start time and tracks. Only local callers may receive a verified local file reference. LAN clients get a relative stream path and scoped playback token. |
| `GET /v1/playbacks/{id}/subtitles?language=…` | Return online candidates for the playing file. |
| `POST /v1/playbacks/{id}/subtitles` | Download the selected candidate by ID and return a playable asset for this session. |
| `GET /v1/files/{id}/stream` | Serve the file with byte ranges. Also support `HEAD` for metadata. |
| `PUT /v1/playbacks/{id}/progress` | Store sequence number, position in milliseconds and event type. |
| `PUT /v1/items/{id}/watched` | Set or clear the watched flag manually and reset the resume point. |

**Local settings.** Expose drive listing, mount, eject and startup preferences under `/v1/volumes`. A folder browser returns child names and opaque IDs scoped to the current volume and mount. Use these IDs to save a library root under `/v1/roots` and request a scan. Reject stale IDs on drive changes. Keep online service credentials, manual matching and drive settings local.

**Remote play and seek.** For LAN clients, mpv uses the container index to translate a time into byte requests. The server opens the authorized file, releases its database connection, then streams with bounded buffers and backpressure. Stop reading on disconnect. Disable response compression on media routes.

Support [HTTP range semantics](https://www.rfc-editor.org/rfc/rfc9110.html#section-14) with `Accept-Ranges: bytes`, accurate lengths, `200` for a full file, `206` plus `Content-Range` for a valid single range and `416` for an unsatisfiable one. Test open-ended and suffix ranges. Use [tower-http ServeFile](https://docs.rs/tower-http/latest/tower_http/services/struct.ServeFile.html) behind authorization where its behaviour matches these tests.

**Save and resume.** Observe mpv's playback clock. Send progress every 10 seconds and on pause, completed seek, stop and end. Save the last known time before shutting down the player. Accept only newer sequence numbers for the active session so a delayed write cannot undo a backward seek. A new session for the same item takes over progress reporting. On clean completion, clear the resume point, mark watched and offer the next episode. Allow manual watched/unwatched changes for credits.

## Setup and trust

Run the service as an unprivileged native process. Local playback needs no pairing or open network port. When explicitly enabling LAN access, configure its address and use HTTPS with a trusted certificate, or provision the server's local CA on the remote HTPC. Verify the server in both the app and [mpv](https://mpv.io/manual/stable/#network). Keep the service private to the home network.

For LAN sessions, approve remote devices from the Pi settings and issue a revocable device token. Store it in the remote OS credential store. Give remote mpv a separate, temporary read token for the selected file and subtitles via IPC using an [authorization header](https://www.rfc-editor.org/rfc/rfc6750.html#section-2.1). Keep credentials out of URLs, command lines and logs. Maintain these playback grants in memory. Extend their idle timeout on authenticated progress reports, including a periodic heartbeat while paused. Close the grant on stop, completion or device revocation.

Resolve opaque IDs under configured roots and reject links that escape them. Never accept client-supplied paths or external playback URLs. Limit scanning to trusted local media, pass file paths as arguments without a shell and restrict probe input protocols. Ship no delete or upload endpoint.

## How to validate the design

1. **Prove playback on the Pi.** Boot straight into the client. Use a wired Xbox controller to play an H.264 MP4 and a high-bitrate HEVC MKV from USB. Test seeking, multiple audio tracks, subtitle overlays, stopping and resume after reboot. Measure dropped frames. Test controller disconnect, reconnection and focus recovery after a player crash.
2. **Prove storage recovery.** Use only the controller to add two folders, enable startup mounting for one disk and leave another manual. Restart with the USB ports swapped, with one disk missing and with no network. Attach the absent drive later. Verify the same titles, no duplicates, no lost history and correct mount preferences. Test safe eject during a scan and while a movie is playing.
3. **Prove online enrichment.** Correct an ambiguous match. Start playback before fetching a subtitle, then attach it without restarting or seeking. Test a wrong release, a stale download after switching movies, exhausted quota, and offline replay from cache.
4. **Validate portability.** Build both apps on Windows, macOS and Linux including ARM64. Test mixed-OS streaming, byte ranges and remote access restrictions. Exercise Bluetooth on the intended controller model, audio hardware and real TVs.

**Proposed performance targets, pending measurements.** For local USB playback with awake disks and compatible media, aim for first frame within 2 seconds and a seek within 1 second. Measure cold boot, drive spin-up and catalogue refresh separately. Repeat during a scan. For optional LAN streaming, test sustained playback and peak bitrate with two clients. Two 80 Mbit/s streams average 160 Mbit/s or 20 MB/s of payload before bursts and overhead.

Original quality here means the server sends the source bytes unchanged. Test [hardware decoding with software fallback](https://mpv.io/manual/stable/#options-hwdec) on each target. HDR output, refresh-rate switching and audio passthrough depend on the complete playback setup. Treat them as separate compatibility tests.

**Later, if needed.** Add individual profiles, discovery or browser administration. Revisit remuxing and transcoding only if a future client cannot play the originals or a remote link cannot sustain their bitrate. Keep any future video conversion off the Pi's local playback path.
