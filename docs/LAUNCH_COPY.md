# prslice — Launch Copy Pack

> **Strict rule**: Every single number below comes directly from actual measured runs in this repository. Do not inflate or fabricate metrics.

---

## 1. Hacker News (`Show HN`)

**Title**:
`Show HN: prslice – Strip PR diff noise locally with Tree-sitter (zero LLM, 100% offline)`

**First Author Comment**:
Hi HN,

I built `prslice` because coding agents made opening 1,000+ line PRs effortless, while reviewing them got much worse — most lines in large diffs are lockfiles, snapshots, formatter rewraps, moves, and renames, burying the 2–20 lines that actually change behavior.

I didn't want another cloud AI code-review bot that uploads private repos, burns API tokens, takes 30 seconds, and hallucinates. So `prslice` is a single offline Rust binary (`6.42 MB`, MIT, zero LLM, zero telemetry) that uses Tree-sitter to do four deterministic things:

1. **AST Noise Stripping** (TS/TSX, JS/JSX, Python, Go, Rust): folds lockfiles/protobufs/snapshots, AST-identical formatting & non-side-effect import reorders, non-pragma comments (never hiding `//nolint`, `@ts-expect-error`, `# type: ignore`, etc.), 1-to-1 cross-file/same-file moves, and strictly local pure renames.
2. **10 Explainable Risk Rules**: scores only remaining behavioral hunks (SQL interpolation, weakened auth guards, swallowed errors, new lint/type bypasses, hardcoded secrets, destructive ops, etc.).
3. **1-Hop Local Blast Radius**: fast parallel pre-filter + Tree-sitter verification (ignoring comments, strings, and imports) to list direct callers across the repo.
4. **4 Output Modes**: terminal summary, `--web` (embedded offline UI on `127.0.0.1:<random-port>`, zero CDN), `--html review.html` (single self-contained offline file you can share with teammates), and `--md` (GitHub PR brief with Mermaid `flowchart LR` + `--max-high-risk 0` CI gate).

**The hardest lesson while building it (Zero False-Hiding)**:
I stress-tested `prslice` on `HEAD~50..HEAD` across `vitejs/vite` (209 files), `fastapi/fastapi` (258 files), and `gin-gonic/gin` (71 files) and manually audited every folded hunk. The first version had real false-hiding bugs in `pure_rename` — it folded single-occurrence property/field swaps like `m.id -> m.rawId` (Vite), `Depends -> Dependency` (FastAPI), and `reflect.Ptr -> reflect.Pointer` (Gin). Fixing that required tightening `pure_rename` to plain `identifier` nodes only, `>= 2` occurrences, and local declaration inside the same hunk. After the fix, false-hides dropped to **0** across all three repos (while still cutting 36.8% noise on Gin's 5,285-line diff) and all 4 real-world traps now live in our 17-case golden test suite.

**Measured numbers (`--release`, Ubuntu 24.04 x86_64)**:
- 50-file AST core engine: `25.39 ms`
- 50-file end-to-end Git PR (`git diff` + single `git cat-file --batch` + AST + risk + 1-hop callers): `64.2 ms` median (`484 -> 4` behavioral lines, `-99.2%`)
- 200-file end-to-end Git PR: `183.4 ms` median (`1,978 -> 4` behavioral lines, `-99.8%`)
- Reproducible demo repo (`python3 scripts/generate_demo_repo.py /tmp/prslice-demo`): `1,155 -> 2` lines (`-99.8%`) in `36.6 ms`, surfacing 1 hidden auth guard bypass + 3 callers.

Would love critical feedback — especially any edge case where you think a noise filter could ever hide real behavioral code!

---

## 2. Reddit

### A. `r/programming`
**Title**: `I built a zero-LLM, offline Rust CLI that strips PR diff noise with Tree-sitter and maps 1-hop blast radius (64ms for 50 files)`

**Body**:
Coding agents made 1,000-line PRs routine, but most changed lines are formatter wraps, lockfiles, snapshots, moved functions, and local renames. Instead of sending diffs to an LLM, I built `prslice` — a single offline Rust binary (`6.42 MB`, MIT) that uses Tree-sitter AST normalization + 10 explainable risk rules + 1-hop local caller scanning.

Key design rule: **Zero False-Hiding** — if Tree-sitter sees a syntax error or can't prove a hunk is pure noise, it stays visible. While stress-testing against `vitejs/vite`, `fastapi/fastapi`, and `gin-gonic/gin`, I caught and fixed real false-hiding bugs in rename detection (`m.id -> m.rawId`, `reflect.Ptr -> reflect.Pointer`, `{ importer } -> { rawImporter }`) and locked them into a 17-case golden trap suite.

Measured end-to-end Git PR timings (`--release`, using `git cat-file --batch`):
- 50-file noisy PR: `64.2 ms` median
- 200-file noisy PR: `183.4 ms` median
- Supports TS/JS, Python, Go, Rust + `.prslice.toml` + `--web` / `--html` single-file offline report / `--md` Mermaid PR brief / `--max-high-risk 0` CI gate.

Reproduce the 1,155-line demo locally in 10 seconds:
`python3 scripts/generate_demo_repo.py /tmp/prslice-demo && prslice main..HEAD --repo /tmp/prslice-demo --web`

### B. `r/rust`
**Title**: `prslice: Single-binary offline PR noise-stripper & 1-hop blast-radius reviewer in Rust (Tree-sitter + rayon + git cat-file --batch)`

**Body**:
Sharing a Rust CLI I built over two weeks: `prslice` (`6.42 MB` stripped binary with thin LTO, zero runtime deps, zero LLM).

Interesting Rust engineering bits:
- Replaced per-file `git show` subprocesses with a single `git cat-file --batch` stream + dedicated stdin writer thread to avoid pipe deadlocks: dropped 200-file end-to-end Git PR latency from `543.1 ms` down to **`183.4 ms`** (50 files: `171.8 ms` → **`64.2 ms`**).
- Uses `thread_local!` Tree-sitter `Parser` reuse and `&'static str` AST node kinds to cut heap allocations; 50-file in-memory AST core runs in **`25.39 ms`**.
- Zero-dependency local HTTP/1.1 server (`std::net::TcpListener` on `127.0.0.1:0`) serving an `include_str!`-embedded offline HTML UI, plus `--html` single-file export with `</script>` breakout escaping.
- Now supports Rust itself (`tree-sitter-rust`) — dogfooding `prslice` on its own commit history (`b8d2d2a..HEAD`, 32 files, 1,417 lines) runs in `138.9 ms` with 29 Rust 1-hop blast-radius hits and 0 false-hides.

### C. `r/ClaudeAI` / `r/Cursor`
**Title**: `Built a free, offline pre-review filter for massive AI-agent PRs — cuts 1,155 lines down to the 2 lines that actually changed behavior in 37ms`

**Body**:
When Claude Code / Cursor refactors a module, you often end up staring at 1,000+ lines of formatting wraps, lockfile churn, moved functions, and renames — and it's way too easy to miss a single weakened auth check or swallowed `catch` buried in the middle.

I built `prslice` (open-source, MIT, 100% offline, zero API keys):
- Run `prslice --staged` before committing agent changes, or `prslice main..HEAD --web` to review a branch.
- Collapses provably pure noise (generated files, AST-identical formatting, import reorders, cross-file moves, local renames, non-pragma comments) — and every collapsed badge expands on click.
- Surfaces High Risk changes (auth guard weakened, SQL interpolation, swallowed errors, new `@ts-ignore`/`nolint`) alongside their 1-hop callers.
- Export a single offline `.html` file (`--html review.html`) or GitHub PR Markdown brief (`--md`).

---

## 3. X (Twitter) / Bluesky

**Main Post (attach the 45-second native MP4 video — do NOT use a YouTube link)**:
> Your coding agent just opened a 1,155-line PR.
>
> Instead of paying for another AI review bot, I built `prslice` — a free, 100% offline Rust CLI using Tree-sitter:
>
> • Cuts 1,155 lines → 2 behavioral lines (-99.8% noise) in 37ms
> • Surfaces the 1 hidden auth bypass + 3 local callers
> • Zero LLM, zero API keys, zero cloud uploads
> • Exports a single offline `.html` report or GitHub PR Mermaid brief
>
> Open-source (MIT). Link + 1-command demo in reply 👇

**Reply**:
> GitHub: https://github.com/GelZoneUNSAS/prslice
>
> Try the exact 1,155-line demo locally in 10 seconds:
> ```
> python3 scripts/generate_demo_repo.py /tmp/prslice-demo
> prslice main..HEAD --repo /tmp/prslice-demo --web
> ```
> Works on TS/JS, Python, Go, and Rust. 200-file Git PR end-to-end in 183ms.

---

## 4. V2EX（分享創造） / 中文技術社群

**標題**：`做了一個零 LLM、100% 離線的開源 PR 降噪與影響半徑審查工具 prslice（Rust + Tree-sitter，50 檔 64ms）`

**內文**：
2026 年用 Coding Agent 寫程式速度很快，但隨之而來的痛點是 PR 動輒 1,000 多行——裡面大多是 lockfile、snapshot、排版換行、搬移函式和純改名，真正改邏輯的可能只有幾行，肉眼審查很容易漏掉藏在裡面的權限放寬或空 `catch`。

市面上多數工具是付費雲端 AI Review Bot，需要上傳程式碼、燒 API 費、等幾十秒又可能產生幻覺。所以我用 Rust + Tree-sitter 做了一個**免費（MIT）、100% 離線、零 LLM、單一執行檔（6.42 MB）**的工具 **`prslice`**：

- **確定性 AST 降噪**（支援 TS/JS、Python、Go、Rust）：自動摺疊 lockfile/protobuf/snapshot、AST 等價排版與無副作用 import 重排、純註解（嚴格保護 `//nolint`、`@ts-expect-error`、`# type: ignore` 等 pragma 註解不摺疊）、1-to-1 跨檔/同檔搬移、以及同區塊本地變數純改名。
- **零誤藏底線**：寧可多顯示雜訊，絕不誤藏真改邏輯的程式碼。實測拿 `vitejs/vite`（209 檔）、`fastapi/fastapi`（258 檔）、`gin-gonic/gin`（71 檔）各 50 個 commit 做人工逐塊稽核，抓出並修正屬性／外部欄位改名誤摺問題後，三個開源大專案皆達成 **0 誤藏**（`gin` 實測降噪 `-36.8%`），並把真實陷阱全部收進 17 案黃金測試集。
- **10 條可解釋風險規則 + 1-Hop 本地呼叫點**：針對剩餘行為變更抓出 SQL 字串插值、權限守衛放寬、吞掉例外、新增 lint bypass 等高風險改動，並透過 Tree-sitter 驗證找出本機 repo 的直接呼叫點（排除註解與字串）。
- **四種輸出模式**：終端摘要、`--web` 內嵌離線審查台（零 CDN）、`--html review.html` 單檔離線分享報告（雙擊即開）、`--md` GitHub PR 摘要（含 Mermaid 影響圖）＋ `--max-high-risk 0` CI 門禁，並支援 `.prslice.toml` 自訂規則。

**實測數據（`--release`，Ubuntu 24.04 x86_64）**：
- 50 檔純 AST 核心：`25.39 ms`
- 50 檔真實 Git PR 端對端（`git cat-file --batch`）：`64.2 ms`
- 200 檔真實 Git PR 端對端：`183.4 ms`
- 內建一鍵示範腳本（1,155 行 → 2 行行為變更，`-99.8%` 雜訊，抓出藏在裡面的權限放寬與 3 個呼叫點）：`36.6 ms`

專案位址：`https://github.com/GelZoneUNSAS/prslice`
歡迎拿自己手邊最吵的分支跑一次 `prslice main..HEAD --web` 試試，如果遇到任何誤藏案例請直接開 Issue 告訴我！
