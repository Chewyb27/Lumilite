# HANDOFF — Lumi-Nite remake

Written for a model that has never seen the original conversation. Keep it current after every milestone.

## Deadline and rules

- Budget ends Tuesday 17 November 2026, 8:59 PM NZ time. It may end sooner. Commit after every working step.
- Branch: `remake` (from local `main` at `9ca49a4`). Tag `comparison-2026-10-31` marks that commit. **Never push.** The user pushes.
- `origin/main` was at `953fab8` on 2026-11-15 (no new commits; local main is 1 ahead with `9ca49a4`, keep it).
- Lumi-Nite leaves out: singing, room life, environments, the motion system, Pi-only features (printer, Minecraft, Pi dashboard).
- Run the real app for anything visible, screenshot it and look. Add a test with each fix or feature.
- Sister work: `C:\Lumi\.claude\worktrees\hand-collision` (branch `claude/hand-collision`, base `upstream/main` `67110e0`). See its own HANDOFF.md.

## Goal

### Part 1 (top priority): installs and runs easily
Someone with a normal Windows PC downloads one thing, runs it, and gets a working companion, with voice if their machine can handle it.

1. Install as it stands; write down every point a non-technical user would get stuck.
2. One-step installer + first run:
   - No manual Python, pip or PATH steps.
   - Text-only chat works within minutes, before any voice download.
   - Voice is a separate optional in-app step: detect GPU/VRAM, pick GPU or CPU, resumable downloads with progress, plain-words explanation.
   - Voice creation: describe a voice, hear the sample, accept or retry. Replies are spoken in it; the voice service starts, stops and recovers by itself.
   - Clear errors that say what to do next. Nothing fails silently.
3. Prove from a clean state (fresh install folder + fresh user data folder). Record install size and time to first reply (text and voice) here.

Done when a clean install reaches a spoken reply with no terminal use, and text-only works without a GPU.

### Part 2 (Lumi-Nite share)
`static/room.js` only sets a relaxed pose and breathing. Make that pose collision-aware for any user VRM: arms and hands rest against the body without passing through. Do not port Lumi's motion system.

### Part 3 (if budget remains)
Compare `luminite/agent.py`, `hermes.py`, `tools.py`, `approvals.py` with Lumi's `server/process/lumi_mcp.py`, `hermes_ws_bridge.py`, `sight.py`, `uploads.py`, `chat_files.py`. Write a ranked gap list in `docs/remake_plan.md` (what to port, what to leave, why), then implement from the top. Priorities: images/files in chat routed to a free vision model; the agent seeing screenshots of its own work; anything that makes coding sessions more reliable. Keep approvals and git freedom levels as strict as now.

## Done

- 2026-11-15: fetched, tagged `comparison-2026-10-31`, created `remake`.

## Doing now

- Part 1 step 1: auditing the current install path.

## Exact next step

- Read `build.bat`, `scripts/build_windows.ps1`, `Lumi-Nite.spec`, `README.md`, `luminite/main.py`, `components.py`, `tts.py`, `voice_design.py`, `chatterbox_server.py`; list sticking points below.

## Commands

(none yet)

## Decisions

(none yet)

## Not verified

(everything)
