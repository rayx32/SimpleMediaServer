# Independent client and server updates

**Design proposal with a runnable Slint preview.** The sample versions below are fictional. The current app supports [user-initiated checks and installation](../README.md#github-builds) from **Settings → Check for updates**. The scheduling and independent switches below are proposals.

Each client updates itself. The server updates once for everyone who uses it. Both default to **Ask first**. Turning off automatic updates keeps checks and prompts enabled.

## What the viewer sees

Open **Settings → Updates**. On a Pi or ROG Ally running both programs, either switch can be changed independently. A paired TV can change only its own client setting. This lets the TV receive interface improvements automatically while the library owner approves server changes.

![Updates settings with separate client and server switches](update-settings.png)

Check in the background after startup if the last successful check is over 24 hours old, then daily with a little random delay. **Check now** refreshes immediately, subject to GitHub rate limits. Always let the library open offline.

| Mode | When a compatible release arrives |
| --- | --- |
| **Ask first** (default) | Fetch release metadata only. Show a prompt automatically on the next idle Home screen. Wait for approval before downloading the program. |
| **When idle** | Automatically download, verify and apply this component when safe. Show progress, allow cancellation before activation and report the result. |

![Client update prompt showing the version, size, change summary, restart impact and three choices](update-prompt.png)

* **Update client** or **Update server when idle** authorizes this exact release. Leave the automatic setting unchanged.
* **Remind me tomorrow** is initially focused. B or Escape does the same thing. Ask again at the first idle opportunity after 24 hours.
* **Skip this version** suppresses this component's release until a newer one arrives. Selecting its row in Settings lets the user reconsider.

Never interrupt playback, a paused film, a keyboard entry or an open dialog. When both updates are available, offer one at a time. Show the other in Settings and offer it on the next return to Home. Restore the previous focus after dismissal. Avoid repeated prompts during library refreshes.

The [server prompt](update-server-prompt.png) explains the impact on other viewers. Approval queues the restart until everyone is idle. A client update only restarts that viewer's app.

### Try the preview

Run from the repository root.

```sh
cargo run --locked -p simple-media-client --example updates
```

Press A or Enter on **Check now** to open the first prompt. Try **Remind me tomorrow**, then select the server row. To simulate playback, reset, press X or P, check for updates and press X or P again. The pending prompt appears after playback ends.

| Xbox | Keyboard | Action |
| --- | --- | --- |
| D-pad up/down | ↑ / ↓ | Move focus |
| A | Enter | Select a row, switch or action |
| B | Esc | Defer the prompt or close the preview |
| X | P | Simulate starting or finishing playback |
| Y | R | Reset the preview |

The rows and buttons also accept mouse clicks. The [standalone example](../crates/client/examples/updates) simulates discovery and decisions in memory. It has no network access, installation logic, real timer for reminders or access to the media library.

## Release contract

Keep one repository. Give [client](../crates/client/Cargo.toml) and [server](../crates/server/Cargo.toml) their own Cargo versions instead of inheriting the workspace version. Each tag builds only its own deployable package across all supported targets.

| Example tag | Cargo package | Example release asset |
| --- | --- | --- |
| `client-v1.8.0` | `simple-media-client` | `simple-media-client-1.8.0-linux-x64` |
| `server-v1.4.3` | `simple-media-server` | `simple-media-server-1.4.3-linux-arm64` |

1. Add [tag filters](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#onpushbranchestagsbranches-ignoretags-ignore) for `client-v*` and `server-v*` to dedicated release jobs. Validate a canonical stable `MAJOR.MINOR.PATCH` against that package's `cargo metadata --locked` version. A mismatch fails publication. Keep installer builds and legacy `v*` bundles separate.
2. Build Linux ARM64 for Pi OS, Linux x64 for desktop and SteamOS, Windows x64 and macOS ARM64. Check the new package against the supported released versions of its peer. Ordinary branch builds and CI artifacts never qualify for updates.
3. Generate one `release.json` and detached `release.json.minisig` for the tagged component. Sign the exact manifest bytes with [Minisign](https://jedisct1.github.io/minisign/) in a protected job for that component. Give only the publishing job release write access. Upload every asset to a draft, verify completeness, then publish with [GitHub release immutability](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) enabled.

Example manifest excerpt for one target, with a placeholder digest.

```json
{
  "format": 1,
  "repository": "rayx32/SimpleMediaServer",
  "component": "client",
  "version": "1.8.0",
  "api": { "min": 1, "max": 2 },
  "min_launcher": "1.0.0",
  "summary": "Loads posters faster and improves controller navigation.",
  "targets": {
    "linux-x64": {
      "file": "simple-media-client-1.8.0-linux-x64",
      "bytes": 23000000,
      "sha256": "<64 lowercase hex digits>"
    }
  }
}
```

### Discover and verify

Use a common Rust update library from both processes. With public releases, no GitHub token is required. Use a separate HTTP client with no media API credentials. Query [GitHub's releases list](https://docs.github.com/en/rest/releases/releases#list-releases) at `GET /repos/rayx32/SimpleMediaServer/releases?per_page=100`. A repository-wide latest release could hide a server update under a newer client tag.

* Follow [pagination links](https://docs.github.com/en/rest/using-the-rest-api/using-pagination-in-the-rest-api) and cache each page with its ETag. Respect [conditional requests and retry delays](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api). On failure, retain the last good state and show the last successful check time. Never interpret partial results as up to date.
* Filter out drafts, prereleases, unrelated tags and versions at or below the installed version. Order each component by [semantic version](https://semver.org/), independent of publication time. Inspect candidates in descending order for the installed platform.
* Verify the signature with the component's public key pinned by the trusted installer. Validate format, repository, tag, component, target, exact filename, size, launcher minimum and API compatibility. Display only bounded plain text from the verified manifest. Reject invalid signatures and conflicting manifests for an existing version. Use a trusted installer refresh for key rotation.
* Download only the matching GitHub asset over HTTPS, with bounded redirects to trusted GitHub download hosts. Stream to private staging, enforce size limits and check SHA-256 before activation. Never execute release scripts. If verification fails, leave the running program intact and report the error.

## Ownership and compatibility

Store each component's policy, last check, pending release and decision in its own private state file outside the library database. Bind approval to component, version, target and manifest digest. A changed candidate needs a fresh decision. Turning auto-update off cancels any uncommitted automatic update for that component. Keep explicit approvals, reminders and skips across restarts.

The server checks independently even when no client is running. Persist a pending prompt until the next local administrator opens the client. On a headless installation, log the available version once and show the prompt in the proposed `simple-media-server updates` command when run interactively. Also support `updates status` and `updates approve <version> <manifest-sha256>` for scripts. Send decisions to the running service so one process owns the state. No response means no approval.

Extend [the shared API](../crates/shared/src/lib.rs) with update status, check, policy and decision operations under `Command::Admin`. Reuse the [local administrator check](../crates/server/src/http.rs) on `POST /v1/command`. Accept a decision and candidate ID only. The server resolves its own assets. A paired device cannot supply download URLs, paths, commands or server approvals.

Add optional server version, API range and capability fields to `GET /v1/status`. Treat a legacy v1 response as supporting only v1. Require an overlapping API range before activating a client. Server updates must retain all supported client protocols, including for offline devices. For a breaking change, ship a bridge release supporting both protocols first. Block incompatible upgrades with an explanation. A user approving one component never implicitly approves the other.

## Installation and restart

Use a small unprivileged supervisor with a stable path. Keep immutable version directories, a per-component active version pointer, one previous working copy and a durable transaction record. One installation lock serializes changes. Recheck compatibility and approval before each switch. The supervisor verifies the signed manifest and staged file itself before starting a candidate. An update requiring a newer supervisor directs the owner to the installer.

| Deployment | Change required |
| --- | --- |
| Pi | Keep both systemd user services. Each launches its own supervised component. Preserve the client boot preference and the server's `enabled` command. A server update must never start a disabled client. |
| SteamOS | The [current installer](../packaging/bundle-steamos.sh) ships one [combined executable](../crates/app/src/main.rs). A one-time installer upgrade replaces it with a supervisor and two separate programs inside the existing Distrobox setup. Keep the same Steam shortcut. Restart only the affected child. Reuse an existing server and stop only a server the launcher owns on actual app exit. |
| Other desktops | Use the supervisor for writable user installations. Wait for process exit on Windows. Replace whole signed, notarized bundles on macOS. For source builds, externally managed installations or missing platform support, show manual upgrade instructions. |

### When is it safe to switch?

* **Client** — Wait for mpv and its bridge to finish, save progress and preserve navigation. For automatic updates, wait for 60 seconds of inactivity on Home. Leave the running server and all other clients alone.
* **Server** — Replace the [single playback heartbeat](../crates/server/src/scan.rs) with a lease per session, renewed even while paused. Expire abandoned sessions after missed heartbeats. Track streaming responses until their bodies close. Wait for every session, scan, subtitle transfer and metadata write to finish. Briefly stop admitting new work, recheck activity under the same lock and abort the switch if busy. Clients reconnect after restart.

### Recovery

1. Stage on the same filesystem, verify space and record the old and new version before stopping the affected child. Keep media, provider credentials, pairing keys and settings outside the program directories.
2. Before a server schema migration, quiesce writers and take a consistent [SQLite online backup](https://www.sqlite.org/backup.html). Require a manual upgrade for irreversible migrations. Hold new writes until startup succeeds.
3. Atomically switch the active pointer. Require a readiness signal within 30 seconds from the new process. The server must own the service lock, open the library and answer authenticated status. The client must render its first frame. Readiness must work offline.
4. On timeout or crash, restore the previous pointer and any pre-migration snapshot before reopening writes. Recover unfinished transactions on next boot. Suppress automatic retries of a failed version and show a useful error with a manual retry option.

## Acceptance scenarios before rollout

* Publish client and server samples in either order, including many interleaved tags. Each installation selects the newest compatible version for its own component and platform.
* Enable automatic client updates and leave the server in Ask first. Only the client can change without approval. Check the reverse configuration, a headless server, a paired TV and a previously skipped release.
* Pause one of two simultaneous viewers, stop the other and start a scan. No server restart occurs until both sessions and the scan end.
* Exercise offline startup, rate limiting, invalid signatures, insufficient space, interrupted downloads, power loss during activation and failed database migration. Preserve watch progress and the last working installation.
* Confirm one Steam shortcut survives each update, a client restart leaves the server running, and Pi startup still respects the saved preference.
