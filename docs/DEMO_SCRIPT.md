# prslice — 45-Second Launch Demo Script

Designed for **X (Twitter), Hacker News, Reddit (`r/programming`, `r/rust`, `r/webdev`), and the 15-second README hero GIF**.

## Pre-Recording Setup (10 Seconds)

```bash
# 1. Build release binary
cargo build --release -p prslice-cli
export PATH="$PWD/target/release:$PATH"

# 2. Generate the deterministic 1,155-line demo repo
python3 scripts/generate_demo_repo.py /tmp/prslice-demo
cd /tmp/prslice-demo
```

**Recording specs**:
- Resolution: `1920x1080` (or `1280x720`), `60fps`, dark terminal theme, font size `18–20pt` (readable on mobile).
- Keep large on-screen captions so the video works **100% muted** on X/Reddit autoplay.
- Crop **0:08–0:20** as the 12-second looping GIF for the top of `README.md`.

---

## Shot-by-Shot Timeline (0:00 – 0:45)

| Time | Action / Exact Command | On-Screen Caption | Voiceover Key Point |
| --- | --- | --- | --- |
| **0:00–0:05** | Run `git diff main..HEAD --stat` then scroll fast through `git diff main..HEAD` showing 1,155 lines of lockfiles, protobufs, Prettier wraps, moves, and renames. | **"Your coding agent just opened a 1,155-line PR."** | Modern coding agents produce huge diffs in minutes, burying real bugs under formatting and generated noise. |
| **0:05–0:09** | Clear terminal and run:<br>`prslice main..HEAD` | **"Zero LLM. Zero API keys. 37ms offline."** | Watch what happens with zero API keys and zero cloud uploads — `prslice` cuts 1,155 lines down to 2 behavioral lines in 37 milliseconds. |
| **0:09–0:18** | Run:<br>`prslice main..HEAD --web`<br>Browser opens immediately showing `1155 changed lines -> 2 behavioral lines (-99.8% noise)` and the single **HIGH RISK** card for `src/auth/permissions.ts`. | **"99.8% noise collapsed automatically."** | Every lockfile, snapshot, Prettier wrap, cross-file move, and local rename is collapsed — leaving only the 1 line that actually changed behavior. |
| **0:18–0:27** | Hover/highlight the `auth_guard_weakened` signal (`admin \|\| member`) and the right-hand **1-Hop Blast Radius** panel listing `canDeleteWorkspace (3 callers)`: `workspaces.ts:4`, `admin.ts:4`, `cleanup.ts:4`. | **"Hidden auth bypass + 3 callers caught instantly."** | Not only does it flag the weakened admin check as High Risk, it shows every local caller impacted across your repo. |
| **0:27–0:33** | Click the `Moved (2)` or `Formatting (3)` noise chip, then click a collapsed card header (`src/billing/shipping.ts` or `src/billing/invoice.ts`) to expand the raw diff. | **"Every collapsed hunk is 1 click away — never blindly hidden."** | Zero false-hiding guarantee: if `prslice` isn't 100% sure a hunk is pure noise, it stays visible. And every collapsed badge expands on click. |
| **0:33–0:40** | Back in terminal, run:<br>`prslice main..HEAD --md`<br>`prslice main..HEAD --html review.html` | **"Paste a Mermaid PR brief or share a single offline HTML file."** | Export a GitHub PR brief with a Mermaid blast-radius graph, a single offline HTML file for teammates, or gate CI with `--max-high-risk 0`. |
| **0:40–0:45** | Show clean end card with repo URL and 2 commands:<br>`cargo install --path crates/cli`<br>`prslice main..HEAD --web` | **"prslice — Free, MIT, 100% offline. Try it on your repo."** | Free, MIT-licensed, single Rust binary. Try it on your own repo in 10 seconds. |

---

## Verified Baseline Numbers (from `scripts/generate_demo_repo.py`)

- **Changed lines**: `1,155 -> 2` behavioral lines (**`-99.8%` noise**)
- **Hunks**: `11` total (`1` behavioral, `10` noise: `3 generated`, `3 formatting`, `2 moved`, `1 pure_rename`, `1 comments_only`)
- **Risk detection**: `1 High Risk` (`src/auth/permissions.ts`: `auth_guard_weakened` + `sensitive_path_change`)
- **1-Hop Blast Radius**: `3` verified callers (`src/routes/workspaces.ts:4`, `src/routes/admin.ts:4`, `src/jobs/cleanup.ts:4`)
- **Release CLI latency**: **`36.6 ms`** median (`35.0 ms` min)
- **CI Gate (`--max-high-risk 0`)**: exits with code **`1`**
- **False-hides**: **`0`**
