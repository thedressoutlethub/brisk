# Brisk — a fast, lightweight Slack client for Windows

## Goal
Replace the official Slack desktop client on Windows with something that starts fast and uses far less RAM,
for our workspaces (retail + wholesale stores).

## Architecture
- **Rust core** (`crates/core`): Web API client, Socket Mode events, SQLite cache. All state lives on disk;
  RAM holds only the visible window. (Done: skeleton + tested cache.)
- **Shell: Tauri 2** (WebView2 already ships with Windows 10/11) — ~10x lighter than Electron.
- **UI: Svelte/Solid, no heavy frameworks**, virtualized message list, lazy-loaded images, one webview total
  (not one renderer per workspace like Slack).
- Windows integration: tray, native toasts, global quick-switcher (Ctrl+K), deep links, autostart.

## Auth (important)
Use an official **Slack app per workspace** with a user token (xoxp-) + app-level token (xapp-) for Socket Mode.
Do NOT lift the desktop client's xoxc/xoxd cookies — it violates Slack's terms and can get workspaces flagged.
Tokens go in Windows Credential Manager (not plain files).

## Feature parity — honest scope
| Tier | Features | API support |
|---|---|---|
| 1 (MVP) | Multi-workspace, channels/DMs/groups, send/receive realtime, threads, reactions, unread/mentions, search, file upload/download, notifications | Full |
| 2 | Edit/delete, mrkdwn + blocks rendering, emoji picker, presence/typing, drafts, reminders, saved items, user profiles, custom emoji | Full/mostly |
| 3 | Canvases, lists, workflows | Partial APIs |
| Not feasible | Huddles/calls, Clips, Slack Connect invites UI, some AI features — no public API; use "Open in Slack" fallback |

## Milestones
1. [x] Core: API client, Socket Mode loop, SQLite cache
2. [ ] Slack app manifest + OAuth/token setup flow, credential storage
3. [x] Tauri shell + sidebar/channel list/message view (paged, lazy-rendered; true virtualization still to do)
4. [x] Composer, threads, reactions, uploads, desktop notifications (DMs + @mentions)
   [x] Tray icon (hide-to-tray, unread badge), read-state sync, edit/delete
   [x] Per-channel mute (local to Brisk), notification click-through (Windows toasts)
   [x] Thread read state (local, followed threads), mentions-only mute mode
   [x] Keyword alerts, scheduled do-not-disturb + snooze
   [x] Message search (Slack search.messages + jump-to-result), edit history (local), links open in browser
   [ ] Sync mute/thread-read/DND with Slack (no public API), true list-virtualization, offline/local search, huddle/canvas deep links
5. [ ] Search, quick switcher, multi-workspace
6. [x] Windows installer (NSIS, per-user, branded) with first-run onboarding and a verified-clean uninstall (CI proves it on real Windows)
   [ ] Code signing (removes the SmartScreen warning), auto-update, memory/startup benchmarks vs Slack

## Targets
Cold start < 1s · idle RAM < 150 MB with 3 workspaces (Slack typically 500MB–1GB+) · 
smooth scroll of 10k-message channel.

## Round 3 (from first real-world use)
- [x] Unread counts + highlight per conversation, scan reports failures instead of hiding them
- [x] Sidebar organization: sections, pin, hide, drag and drop, sort, unread-only, auto-organize, starred import
- [x] Avatars (people and bots), grouped messages, day dividers, consistent SVG icons
- [x] Resizable sidebar/thread panels, native zoom, remembered window size and position
- [x] Notification diagnostics: live-connection indicator + banner, test button, decision log, "every message" mode
- [x] @mention / #channel autocomplete, correct Slack escaping of `& < >`
- [x] Rich bot messages (Block Kit, attachments) and link previews, with click-to-load for unknown image hosts; links we send now unfurl
- [x] Copy message link + message menu, Slack message links open in-app, presence dots + status for DMs (polled, optional)
- [ ] Interactive buttons (needs Slack app interactivity), auto-update, code signing
- [ ] Auto-update, code signing, committed UI regression tests
