# Brisk

A fast, light Slack client for Windows. It starts in about a second, uses far less memory than the
standard client, and removes cleanly.

## Install

1. Download **Brisk_x.y.z_x64-setup.exe** from the latest release (or the `brisk-windows` artifact of a CI run) and run it.
   No administrator rights are needed: Brisk installs for your account only.
2. This build isn't code-signed yet, so Windows may say **"Windows protected your PC"**.
   Click **More info**, then **Run anyway**. (You can compare the file with `SHA256SUMS.txt`.)
3. Leave **Open Brisk and connect to Slack** ticked and click **Finish**. A short guide opens:
   * **Create the app**: one click opens Slack with Brisk's app prefilled; choose your workspace and click Create.
   * **Copy two tokens** from that app (the guide says exactly where) and paste them in.
   * Choose whether Brisk starts with Windows and shows notifications. Done.

Brisk needs Windows 10 or 11 (the WebView2 runtime comes with them; the installer adds it if it's missing).

## Using it

| | |
|---|---|
| `Ctrl` `K` | Jump to any conversation |
| `Ctrl` `G` | Search messages (Slack's operators work: `from:@ann in:#ops has:link`) |
| 🌙 | Pause notifications for a while |
| ⚙ | Keyword alerts, do-not-disturb schedule, start with Windows |
| Right-click a channel | Pin, move to a section, hide, and choose its notifications (default / every message / mentions only / mute) |
| `…` beside the filter box | Sort, show only unread, new section, auto-organize, import starred |
| Drag a channel or section | Reorder and organize; drag the edge of the sidebar or thread panel to resize it |
| `Ctrl` `+` / `-` / `0` | Zoom the whole app in, out, or back to normal |
| `Alt` `↑` / `↓` | Previous / next conversation |
| Right-click a message | Copy link to message, copy text, react, reply, edit, delete (selected text and links keep the normal menu) |
| `@` or `#` in the message box | Autocomplete people and channels (they become real Slack mentions) |

Closing the window keeps Brisk running in the tray so notifications still arrive. Quit it from the tray icon.

Bot and app messages show as Slack shows them: headings, fields, images, buttons, coloured attachments, and link
previews. Link buttons open in your browser; buttons that call back into a bot only work inside Slack. Brisk loads images
from Slack's own hosts automatically; an image from any other site waits for a click (or "always allow this site"), so a
message can't make your PC contact a stranger's server on its own.

Direct messages show a green dot when the person is active in Slack (hollow when away) and their status emoji. Slack's
live presence feed isn't available to apps connected like Brisk, so Brisk asks about the people in your DM list every
few minutes, only while its window is open; you can switch it off in Settings. Clicking a link to a Slack message opens
it inside Brisk.

Unread conversations are bold with a count (red for direct messages and @mentions). Slack doesn't share your sidebar
sections or mute settings with other apps, so Brisk keeps its own layout (sections, pins, hidden channels, sort order)
on this computer; **Organize** can group channels by name prefix or bring in the conversations you starred in Slack.

If notifications don't show up: Settings has a **test notification** button, the state of the live connection to Slack,
and a log of why each recent message did or didn't notify.

## Remove it, completely

Windows **Settings > Apps > Brisk > Uninstall**. The **"Also delete my Brisk data and saved sign-in"** box is ticked
by default. Leave it ticked and nothing of Brisk stays on the computer. Untick it to keep your settings and sign-in
for a later reinstall. Updates never remove your data.

What Brisk stores, and that the uninstaller removes:

| What | Where |
|---|---|
| Program files, shortcuts, Apps entry | `%LOCALAPPDATA%\Brisk`, Start menu, Desktop |
| Settings, cached messages, muted channels, window size | `%APPDATA%\com.thedressoutlet.brisk` |
| Web view profile (also holds your sidebar layout and zoom level) | `%LOCALAPPDATA%\com.thedressoutlet.brisk` |
| Slack sign-in (two tokens) | Windows Credential Manager (`user.brisk`, `app.brisk`) |
| Start with Windows | `HKCU\...\Run\Brisk` |
| Records Windows keeps about Brisk | notification settings, tray-icon preference, cached app name |

Files you saved from Slack to your Downloads folder are yours and are never touched. The WebView2 runtime is a shared
Microsoft component that other apps use, so it stays. Windows' own activity logs (for example Prefetch or
the Event Log) aren't something an app can or should edit.

This is verified on every build: CI installs Brisk on a clean Windows machine, runs it, plants data, then
uninstalls and fails if any Brisk-named file, registry entry or credential remains, or if another program's data was
touched (`scripts/installer-test.ps1`).

## Build

```
cargo test -p brisk-core           # core logic, runs anywhere
cd crates/app && cargo tauri build # Windows installer (tauri-cli 2.13.0)
python3 scripts/make-brand-assets.py   # regenerate icons and installer artwork
python3 scripts/sync-manifest.py       # after editing slack/manifest.yaml
```

See `PLAN.md` for the roadmap and `slack/SETUP.md` for the Slack app details.
