# Handoff: Lumilite on the Pi

Written by Lumi, 15 Dec 2026 (evening). Repo: github.com/Chewyb27/Lumilite, main.
Goal: retire Hermes (the Python agent server on the Pi) and replace it with a **headless
Lumilite build** running on the Pi itself, so coding tasks can be started from a phone
while the PC is off, and verified with screenshots.

Everything below marked DONE is done, committed and on main. Don't redo it.
The parts in "Your job" are open.

---

## What already exists (DONE -- do not rebuild)

### 1. The headless build -- works, proven on real arm64 CI
Cargo features in `Cargo.toml`: `ui` (default -- Windows desktop) and `headless`.
`cargo build --release --no-default-features --features headless` compiles a windowless
agent binary. Verified three ways:
- On Windows: `cargo check` + 145 tests pass, full build passes with both feature sets.
- Docker cross-compile aarch64: passes (rustls, so no openssl-sys; needs libssl-dev).
- **GitHub CI on a native arm64 runner (ubuntu-24.04-arm): the Build step passes in ~71s.**
  This is the authoritative proof. Runs #2 and #3 both built the binary successfully.

Headless specifics that matter:
- `main.rs`: headless main (registry + server, no event loop). `--serve` flag runs the server.
- `browser.rs`: native WebView2 panes are gated `#[cfg(feature = "ui")]`. A `hl` module
  (headless backend) gives each conversation a `chromium --headless=new` process with its
  own `--remote-debugging-port` and profile dir. Screenshots and browser steps drive it
  over CDP -- **same code path as the Windows panes**. So screenshot verification survives
  the migration by design; what's unproven is only whether Chromium works well on the Pi.
- `server.rs`: the three `rfd` file-dialog calls fall back to request-supplied paths in
  headless builds.
- Approvals per-tool policy exists; **unattended/phone-started policy is an open decision**
  (see below).

### 2. CI -- `.github/workflows/build_pi.yml`
- Runs on push to main, PRs to main, and manual dispatch (workflow_dispatch).
- Runner: `ubuntu-24.04-arm` (native, no cross-linker). Rust stable, Swatinem/rust-cache
  keyed `pi-headless`.
- Build step: `cargo build --release --no-default-features --features headless`.
  Binary at `target/release/lumilite`.
- Publish step: `gh release create pi-<run_number+1000>` with the binary attached and
  `sha256: <hex>` in the notes. `permissions: contents: write` is set.

**KNOWN FAILURE -- the open CI bug.** Runs #2 and #3: Build PASSES, Publish FAILS
(exit 1, ~3 seconds in). Logs are auth-walled (403 for anonymous API reads; the
`checks/.../logs` endpoints 404 without sign-in), so nobody has read the actual error.
Suspected cause: the old tag scheme (`pi-<run+16>` -- e.g. run 3 would try `pi-19`) may
collide with existing tags; the annotation just says "Process completed with exit code 1."
Commit `2731197` (just pushed, run #4) changes the tag to `pi-<run+1000>` (unique forever)
and adds a `set -x` retry so the real error appears in the log if it fails again.
**First task for whoever picks this up: check whether run #4 passed or failed; if failed,
the log now shows why.**

To read CI status without signing in (Lumi's method, works fine):
- `https://api.github.com/repos/Chewyb27/Lumilite/actions/runs?per_page=5` -- statuses
- `.../actions/runs/<id>/jobs` -- per-step success/failure + timings
- `.../check-runs/<job_id>/annotations` -- the one-line error annotation
Full step logs need a signed-in browser session.

### 3. Pi updater -- `scripts/update_pi.sh` + `scripts/lumilite.service`
- `update_pi.sh`: needs only curl + jq + sha256sum. Finds the newest `pi-*` release by
  published_at, refuses to install if the notes lack a sha256, verifies the download,
  smoke-tests the binary for 10 seconds before swapping it into `/usr/local/bin/lumilite`,
  restarts `lumilite.service`. Has a `--check` mode (report latest vs installed, no
  changes). SHA extraction from release notes was tested against all note formats.
- `lumilite.service`: systemd unit -- user `lumilite`, state dir `/var/lib/lumilite`,
  `ExecStart=/usr/local/bin/lumilite --serve --data-dir /var/lib/lumilite`,
  Restart=on-failure. Deliberately not hardened (it must run builds/tests on user code).

Neither script has ever run on the Pi. They are written-but-unexercised.

---

## Your job (in order)

1. **Get one green `pi-*` release.** Check run #4 (push of `2731197`). If Publish failed
   again, read the log (signed-in browser) -- it now retries with `set -x` so the error is
   visible. Fix it, push to main. The binary has never successfully been published; until
   this happens nothing else can be tested on the Pi.

2. **Install on the Pi** (SSH access; the Pi has NVMe, no disk worries):
   - `apt install chromium` (this is the spike -- see 4).
   - Create the service user + dirs: `useradd -r lumilite`, `/var/lib/lumilite`.
   - Install the unit + updater from `scripts/` in the repo, `systemctl enable --now lumilite`.
   - Run `scripts/update_pi.sh` for the first real install of the binary.

3. **First end-to-end run.** Start a task via the Lumi server delegate path pointed at the
   Pi build; confirm the agent runs, edits, builds and runs tests. This is the first time
   the `hl` backend has executed at all -- treat it as a smoke test of everything at once.

4. **The Chromium spike (the one unproven design claim).** On the Pi:
   `chromium --headless=new --remote-debugging-port=9222` against a local page, take a
   screenshot through CDP. If Chromium is too heavy for the board or misbehaves, the
   screenshot loop needs a plan B (e.g. skip-verification-while-away), and Chewy should
   hear that before anything is promised about phone-started verification.

5. **Approval policy -- Chewy's decision, not yours.** Phone-started tasks currently hit
   the normal per-tool approval flow, which blocks on someone being present. Decide (with
   Chewy) what unattended tasks may run without asking: read/edit/build/test yes, shell
   arbitrary? Network? Push? Write the policy into the Lumi server's delegate config and
   document it.

6. **Then retire Hermes** -- only after 1-5 survive real use for a few days. Hermes'
   container is standalone; nothing else in the stack talks to it. Kill the container,
   delete the bridge hacks.

---

## Facts that will save you time

- `static/app.js` has LF endings; PowerShell `Set-Content` will rewrite it -- use
  `[System.IO.File]::WriteAllText` with explicit UTF8 no-BOM if you must touch it.
- Bash syntax checks: `docker run --rm -v "${PWD}:/src" -w /src bash:5 bash -n <file>`
  (WSL on this PC is broken; Docker Desktop must be started first).
- Untracked junk at repo root (`.claude/`, `docs/vrm_*`, `*.py`) is Chewy's scratch --
  do not commit or delete it.
- The installed Windows exe in `C:\LumiNite-Sandbox\Data` is stale vs the repo; the repo
  build is the truth.
- `git push` to main works from this workspace. No `gh` CLI installed; use
  api.github.com JSON endpoints (read) or a signed-in browser (logs).
- Release tags so far: `build-<n>` (Windows installer, release.yml) and `pi-*` (this
  workflow, currently failing). `build-88` was latest when this was written.

## Where things live

- `Cargo.toml` -- feature defs (`ui` default / `headless`)
- `src/main.rs` -- headless main, `--serve`
- `src/browser.rs` -- `hl` headless backend + `#[cfg(feature = "ui")]` panes
- `src/server.rs` -- `--serve`, rfd fallbacks (~lines 334, 1006, 1034 before recent edits)
- `.github/workflows/build_pi.yml` -- the CI job above
- `scripts/update_pi.sh`, `scripts/lumilite.service` -- Pi deployment
- The wider plan (why, not just what): `docs/remake_plan.md` and Chewy's messages of
  14-15 Dec -- the decision was "replace Hermes with headless Lumilite; keep Python Lumi
  server as the face; delegate, don't merge UIs."