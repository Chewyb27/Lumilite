# The Browser tab: a live page both Lumi and the user can drive

Goal: a fifth tab next to Mind / Code / Notes / System that shows a real browser page — Lumi's test server, a built
UI, anything on localhost — live, and lets BOTH sides interact: the user clicks and types in it, Lumi clicks and
types in it, both see the same page in real time.

## Why this is cheap here

The hard machinery already exists and is proven:

- `src/shots.rs` already spawns Edge/Chrome with a throwaway profile and speaks CDP over `tungstenite`
  (WebSocket, JSON messages). The `Cdp` helper (send/recv/drain, `Runtime.evaluate`, `Input.dispatchMouseEvent`)
  and the localhost/workspace target guard are reused as-is — only the one-shot lifecycle changes.
- Events already flow turn -> window over server-sent events (`GET /api/turns/<id>/stream`, server.rs:641,
  `turn_stream` at :1086). Frames get a new event type.
- The frontend already has tab plumbing (`setPanel`, `work-seg` buttons in index.html:100-105).

What did NOT exist and had to be verified: how a page can be shown live inside this app. Two answers, in order of
preference:

### Rendering A: WebView2's own remote debugging (the "Claude Code Desktop" answer)

Lumilite's window IS WebView2 (wry/tao, `WebContext` sharing one user-data folder). WebView2 can be told to listen
for CDP connections: `--remote-debugging-port` via the environment (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`) or
`AdditionalBrowserArguments` policy, before `EnsureCoreWebView2Async` (this is exactly what Playwright's WebView2
docs and VS's WebView2 debugger do). So a hidden WebView2 inside the window could in principle be driven — and
read — by the same CDP code `shots.rs` already has.

Problems found in the code, which is why this is the fallback and not the plan:

- The app has ONE webview (main.rs:162) and a navigation handler that pins it to the app origin. A second, hidden
  webview needs wry's `build_as_child` plus manual `set_bounds` per layout — and it renders with the SAME
  WebView2 process/user data as the main window, so its cookies/storage are the app's. A clean sandboxed profile
  (what Claude Code's pane uses) would need a second `WebContext`, i.e. a second WebView2 environment. Doable, but
  that is the fiddly 20% of the work.
- Every frame would still need screencast/`Page.captureScreenshot` over CDP to reach the panel — no native pixels.

### Rendering B: the visible-browser pane, native WebView2 (chosen)

wry 0.57 supports building a webview as a CHILD of the window with manual bounds (`build_as_child`, `set_bounds`) —
this is supported, documented, multi-webview-in-one-window. So the Browser tab can host a real, native WebView2
pane showing the page: real rendering, real input, no frame relay, no lossy jpeg.

And the same WebView2 can be given `--remote-debugging-port` on its own dedicated user-data folder (a `WebContext`
created for the browser tab only), which makes the page CDP-controllable — by the app itself (Rust can speak to
its own webview's debug port) and by me through the shots.rs CDP code. One page, one engine, two drivers:

- User: clicks and types natively in the pane. Nothing to relay.
- Lumi: `browser_*` tools over CDP — navigate, evaluate, click, type — exactly the existing shots machinery.

This is the honest shape of what Claude Code Desktop has (a sandboxed Chromium pane in the app that the agent
drives) achieved with less machinery than a screencast relay, because the page is rendered natively and the agent
attaches rather than streaming video.

## Architecture

### Rust side — new `src/browser.rs`, one session per conversation

- When the Browser tab is opened: create a dedicated `WebContext` (own user-data folder under
  `<data>\browser\<conversation>\`) and a child webview sized to the tab's pane (wry `build_as_child` +
  `set_bounds` on resize, same as the main window's layout handler). Start it with
  `--remote-debugging-port=<fixed per session>` (chosen free port, stored in the session) so CDP clients can
  attach to this webview's renderer target.
- Session state in a registry keyed by conversation id: child webview handle, debug port, current URL,
  viewport size, last-user-input timestamp, screencast-on flag (only needed if a viewer outside the window ever
  wants frames — not for the tab itself).
- **Lumi input in**: tools `browser_open {url}`, `browser_click {selector|x,y}`, `browser_type {selector, text}`,
  `browser_key {key}`, `browser_eval {js}` (guarded), `browser_state` (current URL + a fresh full-res
  `Page.captureScreenshot` for her eyes — shots::capture already does this), `browser_close`. All go through the
  existing `Cdp` helper against the session's debug port. Approvals: reuse the `screenshot` gate style;
  `browser_open` refuses anything shots' `target_url` would refuse (localhost or a workspace file) unless the
  user has allowed that site for the session.
- **Conflict rule**: the pane records the user's last pointer/key timestamp; `browser_*` tools while the user has
  driven in the last ~1.5s return "the user is driving the page right now" instead of acting. One driver at a
  time, enforced by timestamps, not locks.
- **User URL bar**: the tab has a URL bar + Reload; typing navigates the child webview directly (native), and the
  app mirrors the URL into the session for `browser_state`.
- **Input to Lumi's side is NOT relayed** — there is nothing to relay; she acts through CDP on the same page.

### Frontend — `static/browser.js`, a fifth `work-seg` button

- index.html: `<button data-panel="browser" title="A live page for testing">Browser</button>` + a
  `<section class="browser-view">` with: URL bar (editable + Reload), the pane host element (the child webview is
  positioned over it; the page only asks the server for bounds), and a small status line (who is driving).
- The pane is created by the NATIVE side (wry), so the frontend's job is only: tell the server the pane's rect on
  layout/resize/switch, and show the status. No canvas, no frame decoding, no input relay JS.
- Tab persists across conversation switches because the session is keyed by conversation.

### Lifetime & privacy

- Browser session lives per conversation, closed when the conversation is deleted or the app exits; a 10-minute
  idle timeout closes the webview otherwise.
- Dedicated user-data folder per session keeps it clean (no app cookies, no extensions) — the same guarantee
  shots.rs gives, now visible. The target guard keeps navigation from wandering off-machine by default.

## Staging (each step ships alone)

1. **Pane + session** (browser.rs: dedicated WebContext + child webview, bounds sync, per-conversation session,
   URL bar + Reload, idle close) + the tab itself. ~1-2 days. The user can already browse and interact natively;
   I can attach but haven't been given tools yet. **DONE (2026-12-13, commit 87d2414).**
2. **Lumi's tools** (browser_open/click/type/key/eval/state over CDP on the session's port, the one-driver rule,
   approvals, persona line, `browser_state` screenshot). ~1-2 days. Then both sides drive the same page.
   **DONE (2026-12-13): one `browser_page` tool** -- shots::pane() connects over the pane's debug port and runs
   screenshot-style steps (click/hover/type/press/scroll/wait/eval), then reports the page state. The one-driver
   rule lives in browser::last_user_input (the frontend posts /api/browser/touch on user clicks); approvals reuse
   the screenshot gate pattern.
3. Polish: remember last URL per conversation, viewport presets, "give me control back" button, optional
   screencast frames only if an external viewer ever needs them. ~1 day.

## What I'd watch out for

- wry child webviews need manual bounds on every layout change (tab switch, sidebar collapse, window resize) —
  the app already has resize hooks to hang this on; it's fiddly but not hard.
- A CDP port on the webview is a real debug endpoint: bind it to 127.0.0.1 only, choose a random free port per
  session, and tear it down with the session.
- The navigation handler that pins the main window to the app origin must NOT be applied to the browser pane —
  it needs to allow navigation to the allowed targets.
- Don't let `browser_*` tools run while `agent::busy()` is false but a turn is mid-flight — gate on conversation,
  not global busy.

## Rough effort

Total ~3-6 working days for all three steps. Step 1 alone (you browsing and clicking a live page in the tab) is
1-2 days and is worth shipping by itself.