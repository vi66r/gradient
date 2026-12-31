# Gradient

A native browser prototype: Rust + GPUI for the interface, system WebKit for web content. macOS is running and tested; Linux's WebKitGTK/X11 adapter is implemented but has not been built or run on Linux yet.

## Run on macOS

Install Rust and Xcode Command Line Tools, then:

```sh
scripts/bundle-macos.sh release
open dist/Gradient.app
```

The repository pins Rust 1.96 and dependency versions through `Cargo.lock`. Use `scripts/bundle-macos.sh` for a faster debug build, or `scripts/bundle-macos.sh universal` for Apple silicon and Intel in one app (`rustup target add x86_64-apple-darwin` first). Bundles are ad-hoc signed unless `SIGNING_IDENTITY` names a Developer ID certificate.

The app uses Gradient's leaf with an engraved starburst. `assets/icon.png` is the default dark icon; `assets/icon-light.png` is its light alternative. Both are bundled as multi-resolution macOS icons. Use `GRADIENT_ICON_APPEARANCE=light scripts/bundle-macos.sh release` to select the light icon for Finder and the Dock. Icon selection is a build setting; the browser interface still follows system appearance independently.

To make a notarized release ZIP, sign Xcode in to an account on your Apple team, then run `SIGNING_IDENTITY="Apple Development: …" DEVELOPMENT_TEAM=<team ID> scripts/release-macos.sh`. It builds universal, has Xcode re-sign it with the team's Developer ID and notarize it, verifies the stapled app, and writes `dist/Gradient-<version>-mac.zip`.

Release builds update themselves with [Sparkle 2](https://sparkle-project.org). `scripts/bundle-macos.sh` (any profile but debug) fetches the pinned Sparkle release (`scripts/fetch-sparkle.sh`, checksum-verified, kept in `target/sparkle/`) and writes the feed, `https://apps.rafi.network/gradient/appcast.xml`, and the public update key, `scripts/sparkle-public-key`, into Info.plist. The private key lives only in the credential store as `gradient/SPARKLE_PRIVATE_KEY`. After publishing a ZIP, add it to the feed in the apps-catalog repo, then deploy the catalog:

```sh
/Users/rafi/Developer/devops/bin/rafi-vault run gradient --only SPARKLE_PRIVATE_KEY --redact-output -- \
  /usr/bin/python3 /Users/rafi/Developer/skooma-cat/scripts/appcast.py dist/Gradient-<version>-mac.zip \
  ../apps-catalog/public/gradient/appcast.xml \
  https://api.rafi.network/storage/v1/object/public/gradient-releases/Gradient-<version>-mac.zip
```

The feed only ever gains versions; `appcast.py` refuses one that's already there. Debug builds and test copies carry no feed and never look for updates.

For an isolated development profile:

```sh
GRADIENT_DATA_DIR=/tmp/gradient-dev dist/Gradient.app/Contents/MacOS/gradient https://webkit.org
```

Normal app state lives in `~/Library/Application Support/Gradient`. A profile UUID selects a separate persistent WKWebView website data store, managed by WebKit in its own system location. Moving only `session.json` does not move cookies or website storage. Only one app instance may open a profile.

## What works

- Native vertical tabs, URL/search field, back/forward/reload, new-window links, and URL copying. Copy buttons briefly show a checkmark without moving the page.
- Local files: HTML, PDFs, images and text open from the address field (a `file://` URL or an absolute path such as `/Users/…` or `~/…`), from **File → Open File…** (⌘O), or by dropping files from Finder onto the window. Drops on the sidebar or a start/resting page open new tabs. Drops on a page go to the page first, so upload drop zones keep working; if the page doesn't take the drop, the file opens in a new tab instead of replacing it. On macOS a file loads with read access to its own folder only, so a local page's relative images and stylesheets work and it can link to sibling files. The resting address field shows the file name with a document icon; focus shows the full `file://` URL, which Copy Address copies. Local files never fetch icons and can't be shared with agents. Normal file tabs restore after a restart; a file that has since moved shows the error screen with **Try again**. Web pages can't navigate to or open local files: WebKit refuses it, and Gradient's own navigation policy refuses it too.
- Normal tab/session recovery with atomic saves. Restored background tabs stay unloaded until selected. Live tabs retain their page state when switched away from.
- Site icons in the sidebar. After a normal tab loads, the shell reads the page's declared icon, fetches it without cookies (256 KiB cap), and caches it per host in the profile's `icons/` folder for 7 days, keeping at most 500. Private tabs never fetch icons.
- Media controls in the sidebar (macOS). When a tab plays audio, its cell expands with play/pause and a page mute that also covers Web Audio and cross-origin frames, including for background tabs. Pages that publish a Media Session (Spotify, YouTube, SoundCloud) also get previous/next track buttons, which run the page's own handlers. A cell you paused stays so you can resume; otherwise it collapses about 2.5 s after playback stops. Playback state and mute use WebKit private SPI (`_isPlayingAudio`, `_setPageMuted:`), as Safari does. Track skips use `navigator.mediaSession` from an isolated script world, which pages can't observe. Each selector is checked first, so the feature switches off if WebKit removes one.
- Private tabs use ephemeral engine storage, are omitted from saved sessions and recently closed tabs, and cannot be shared with agents.
- On macOS, closing, suspending, returning to the start screen, quitting, and browser-initiated navigation (Back/Forward including swipes, Reload, addresses loaded from the address field or an agent in a shared tab; agents on trusted sites skip it) check for edits the user made. Only work the user produced counts: typing or changes in form fields (search fields excepted), rich-text edits, and clicks or typing inside content Gradient can't inspect. Settled pages proceed quietly. A page's own links, redirects and frame loads are never delayed or guarded. Cancel preserves the page. Quit also checks Request Lab drafts; session-write failures require a separate explicit choice. See the work-protection limits below.
- App links, as in Safari (macOS). When a page's link, form or redirect goes to a non-web scheme (`mailto:`, `tel:`, `sms:`, `facetime:`, `zoommtg:`, `slack:`, `spotify:`, `vscode:`…), WebKit cancels the navigation and Gradient asks "Open “Mail”?", naming the site and the scheme. Cancel is the default; Open hands the link to the app macOS has registered. A link typed into the address field takes the same path.
  - Only the active tab's main frame can ask. Embedded frames, such as ads, are cancelled silently.
  - One prompt per tab at a time. After Cancel, that tab can't ask for the same scheme again until its next page commits.
  - Schemes with no app show a notice.
  - Never handed off: `file:`, `javascript:`, `data:`, `blob:`, `about:`, `x-apple…`, `applescript:`, `help:`, `x-man-page:`, and network-volume and shell schemes (`smb:`, `afp:`, `ftp:`, `ssh:`, `telnet:`, `vnc:`…). Links over 8 KiB are refused.
  - Private tabs can hand off too.
- Manual suspension under **Tab → Suspend Tab**. Resuming reloads the URL.
- System WebKit's GPU rendering; the local WebGPU cube renders successfully on the tested Mac. No application-side screenshot or texture-copy pipeline.
- **Compact sidebar.** The toggle at the right of the traffic-lights row (or **View → Collapse Sidebar**, ⌘⇧L) shrinks the sidebar to square tab icons, Space dots and the footer's tools; a tab playing sound gets a mute badge. The toggle to expand sits under the traffic lights. The choice is remembered. The address bar stays at the top of the page, in the page's own color, whichever way the sidebar is.
- **Tab folders.** **Tab → New Folder with Tab**, a tab's **Move to Folder** menu, or the folder button on the New Tab row makes one. Click a folder to open or close it (a closed one still shows the tab you're on), double-click to rename it, and right-click for the rest; removing a folder keeps its tabs. Drop a tab on a folder to put it in, or on New Tab to take it out. Folders belong to their Space, show in every layout, and come back after a restart. ⌘1–⌘9 and next/previous tab skip what a closed folder hides.
- **Where tabs go.** A new tab opens beside the New Tab button: on top of the loose tabs in the sidebar, at the end of a strip. A link or a duplicate opens below its tab, in the same folder. Closing a tab you just opened goes back to the one you were on; reopening one puts it back where it was.
- **Rearranging tabs.** Drag a tab up or down the sidebar; the list makes room as it passes. Drop a tab on another Space's chip to move it there (it reloads, since Spaces don't share website data).
- **Windows.** Drag a tab clear of the list to give it a window, or drop it on another Gradient window to move it there; the tabs nested under it go along. **File → New Window** (⌘N), **Tab → Move to New Window** and **Move to Window** do the same. The first window has every Space; each other one shows a single Space, with its own tabs, folders and layout. Close Window is ⇧⌘W: another window's tabs can be reopened from the first with ⇧⌘T, and the first window, closed while others are open, comes back with ⌘N. Windows reopen at launch where they were. Private tabs stay in their window.
- **Tabs opened from a tab** nest under it, one level deep, and fold away with it. Back on such a tab, with nothing left to go back to, closes it and returns to the tab it came from, in whichever window that is.
- **App windows.** A tab's pop-out button (beside its ✕) or **Tab → Open in App Window** moves the live page into a window of its own, with no sidebar or toolbar: only a slim strip in the page's color. The strip's handle opens Back, Forward and the return button, which moves the page back into the browser window as a tab, in the place it left; nothing reloads either way. The window glides out of the card and back onto it (not with Reduce Motion). The page keeps its Space's sign-ins, permissions and history, and pages it opens in new tabs go to the browser window. App windows reopen at launch where they were.
- **Updates.** Release builds check for a new version once a day and ask before downloading it (**Gradient → Check for Updates…** checks now). Downloads must carry Gradient's update signature and Developer ID signature, or Sparkle refuses them. A check sends only the app's name and version (in its user agent); Sparkle's system profiling stays off.
- **Settings** (⌘, or the gear in the sidebar footer) and **History** (⌘Y or the clock) open in the page card, as the Request Lab does. Settings holds the default browser, the search engine, search suggestions and agent setup for every Space, and the current Space's history, website data, site permissions (agent trust included) and extensions. History lists the Space's pages by day, searchable, with each removable and recent ranges clearable.
- Address suggestions from history, open tabs and, unless turned off in Settings, the search engine. Only searches are sent to the engine (never addresses), without cookies, and never from the Private Space.
- Native **Request lab**: HTTP methods, custom headers and body, status/timing/size, formatted JSON responses, and cURL export. Requests run off the UI thread, have a 30-second timeout, and cap displayed responses at 2 MiB. Redirects are returned for inspection rather than automatically followed.
- WebKit Inspector and a small opt-in local MCP server.

On Mac, use ⌘T, ⌘O (open file), ⌘W, ⌘⇧T, ⌘L, ⌘R, ⌘[ / ⌘], ⌘1–⌘9 (a tab; ⌘9 the last), ⌘⇧] / ⌘⇧[ or Control-Tab (next/previous tab), **⌘⇧C** (copy URL), ⌘Z / ⌘⇧Z (undo/redo, in pages too), ⌘M, ⌘H, ⌘⇧N (private tab), ⌘⇧J (request lab), ⌘Y (history), ⌘, (settings), and ⌘⌥I (Inspector). Linux uses Control in place of Command.

Request lab data stays in memory and is separate from page cookies and sessions. cURL exports can contain credentials you entered; copying is explicit. Collections, environments, cURL import, and request cancellation are not implemented yet. Proxyman-style interception remains a later milestone.

## Local MCP

**Settings → Agents** connects an agent: it copies the setup command for Claude Code or Codex, or the config for other MCP clients, with this copy of Gradient's own path filled in, and shows which agents are connected. Agents connect as they start, so keep Gradient running and start a new session after the setup. The config looks like this:

```json
{
  "mcpServers": {
    "gradient": {
      "command": "/Applications/Gradient.app/Contents/MacOS/gradient",
      "args": ["mcp"]
    }
  }
}
```

For a development profile, set the client's `GRADIENT_DATA_DIR` environment variable to the same value as the app; what Settings copies includes it. The bridge does not start the GUI or acquire its profile lock.

Agents see nothing until you open a tab to them with the agent button beside its address, or **Tab → Share with Agents…**. There are two levels, and only you can grant either, in Gradient:

- **Shared** (untrusted): one tab, in memory, on its exact origin (scheme/host/port), until you stop it, the tab changes origin, is suspended or closed, or Gradient quits. Agents read only the text a person can see (hidden, off-screen, tiny, transparent and background-colored text is left out), click and type as real input (`isTrusted` events, which need the tab on screen; otherwise they fall back to scripted events and say so), and stay on the origin. Before a click that may submit or change something (a form's submit button, or labels like Pay, Send, Delete), Gradient asks you. Password and file fields can't be filled. The card glows in the accent color.
- **Trusted**: a site you trust, remembered with its site permissions (per Space) until you stop trusting it there or reset the site's permissions. Every tab on it is open to agents, with no prompts: screenshots, HTML and an accessibility outline, console messages and uncaught errors, network loads (URL, method, status, type, size, time), JavaScript in the page, real key presses (tab in front), uploads of local files (25 MB in all), and navigation anywhere, skipping the unsaved-work prompt. The card glows amber. Trust only sites you develop or fully control.

Agent scripts run in a WebKit content world of their own, which shares the page's document but none of its JavaScript, so a page can't rewrite what an agent reads or detect it reading. Their inputs travel as data, never spliced into code. The console hook and network log run only while a site is trusted. Each action checks the tab's access before every step, so stopping access in Gradient stops an action partway; a brief brightening of the card's glow shows each one.

Tools: `browser_tabs`, `browser_read_page`, `browser_navigate`, `browser_click`, `browser_fill` for both levels; `browser_screenshot`, `browser_read_dom`, `browser_console`, `browser_network`, `browser_eval`, `browser_press_key`, `browser_upload` for trusted sites. Selectors must match exactly one element. Page content is untrusted website data.

`browser_navigate` acknowledges `navigation_requested`, not a completed load: in a shared tab a local confirmation may still be required. Actions return an error while a page check or confirmation is pending; callers can retry after the user decides.

The transport is a Unix socket with mode `0600` inside a `0700` profile directory, with bounded messages, concurrency, and request deadlines. There is no TCP listener or website-to-native command bridge. This restricts access to your OS account, **not to one particular agent client**: any process running as you can connect and use tabs that are shared or on trusted sites. A local transport does not imply the model runs locally.

## Development checks

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
# macOS: real WebKit checks in an ephemeral data store
swift scripts/check-work-protection.swift
swift scripts/check-app-links.swift
swift scripts/check-file-urls.swift
python3 scripts/test-server.py --port 8765
```

To check the unavailable-page crash regression against a built app:

```sh
python3 scripts/check-offline-start.py
```

The demo tabs require this local server to stay running. If it stops, a newly opened demo shows an error with **Try again**; restart the server and retry.

Open `http://127.0.0.1:8765/` for text input, tab preservation, links, scroll, and website storage checks. `/gpu` runs a WebGPU 3D cube and reports API availability; its displayed frame rate is a diagnostic, not a controlled benchmark. `/api/echo` is the request-lab target.

```sh
python3 scripts/check-mcp.py --profile /tmp/gradient-dev
# After sharing only the localhost interaction-test tab:
python3 scripts/check-mcp.py --profile /tmp/gradient-dev --shared-fixture
```

For agent access end to end, run a debug build against the fixture server with `GRADIENT_TEST_AGENT=share` or `trust` (debug builds only: it opens the loopback fixture page to agents without the prompts), open `http://127.0.0.1:8765/agent`, keep the window on screen, and run:

```bash
python3 scripts/check-agent.py --profile /tmp/gradient-dev --mode share
```

The shared-fixture check changes only the disposable fixture's counter and text input. The default check verifies no tabs are exposed.

## Linux path

The source selects GPUI's X11 backend and embeds WebKitGTK via Wry. XWayland is required in a Wayland session. It needs GTK 3, WebKitGTK 4.1, and the native build dependencies required by GPUI, including X11/XKB, graphics, and font libraries. Build with `cargo build --locked` on Linux. Native Wayland embedding, distro packaging, IME, accessibility, and GPU compatibility remain unverified. WebGPU parity with macOS is not assumed.

## Current boundaries

This is a working first prototype, not a hardened daily-driver browser. Safari-level privacy and aggressive performance are acceptance targets, not achieved claims. It has no custom tracking/content blocker, privacy settings, full browser sandbox distribution, password manager, extensions, download manager, or camera/microphone permission UI. Site permission requests and downloads are denied for now. Network failures still need a complete error-page flow.

Local files have limits. A local page's links to files outside its folder don't load (WebKit grants only that folder), and its `target="_blank"` links to files don't open. Folders can't be shown. On Linux, Gradient-started file loads are admitted but file-to-file links and page drops are not, because Wry's Linux handler doesn't say which frame started a navigation.

Automatic tab eviction remains disabled. Work protection is a **heuristic, not the site's `beforeunload` contract**. On macOS an isolated [WKContentWorld](https://developer.apple.com/documentation/webkit/wkcontentworld) checks controls the user changed (trusted input/change events) against their DOM defaults, observed rich-text edits, open shadow roots, and same-origin frames. Values set by the page itself, playing media, and untouched canvas/embed content or cross-origin frames don't count. Resetting a form or updating its defaults after saving can clear its warning. Opaque content the user worked in, unavailable scripts, probe errors/timeouts and exceeded scan limits warn conservatively. Probes run on demand, without background timers or a website-to-native message handler. Temporary field/editor comparisons remain inside the isolated JavaScript world; Rust receives only risk and revision metadata, and no draft values are persisted.

Native navigation holds WebKit's original decision and request through the confirmation, preserving POST bodies, history, reloads, and redirects. Approval is checked against the page again before proceeding; new observed edits invalidate it. It cannot reliably infer arbitrary SPA save state, unobserved programmatic rich-text changes, JavaScript-only editors, closed shadow roots, Web Audio, calls, or all frame lifecycle changes. Crashes and force quit are not protected. Confirmed destruction still loses drafts; session recovery restores addresses only. Work protection uses no private WebKit APIs. Linux retains conservative shell discard warnings; this native navigation guard is macOS-only and Linux remains untested.

The repeatable macOS regression suite measures optimized builds including attributed WebKit/Metal helpers; see [PERFORMANCE.md](PERFORMANCE.md). Safari comparisons, battery/energy measurements, and complex real-site workloads remain unverified.

Some features call WebKit's private API (SPI), as Safari-adjacent browsers commonly do, so a WebKit update can change or break them: media state and muting (`_isPlayingAudio`, `_setPageMuted:`, the now-playing session), find in page (`_findString:…`), the page's top color (`_sampledPageTopColor`), device capture settings, and paint timing. Builds that use SPI aren't eligible for the Mac App Store.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option. `vendor/gpui-pre-macos` is Zed Industries' GPUI macOS backend (Apache-2.0) with local changes described in `vendor/README.md`.
