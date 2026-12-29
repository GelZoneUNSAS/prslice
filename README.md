# prslice

**Stop reading 1,500 lines of AI-generated diff noise. See the 60 lines that actually change behavior — 100% offline, deterministic, zero LLM, `<200ms`.**

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](#license)
[![Zero LLM](https://img.shields.io/badge/LLM-Zero%20API%20Keys-brightgreen.svg)](#why-zero-llm)
[![Offline First](https://img.shields.io/badge/network-100%25%20Offline-success.svg)](#offline-review-ui)

Modern coding agents open 1,000+ line PRs in minutes, yet most changed lines are pure noise: formatting wraps, import reorders, cross-file moves, variable renames, lockfiles, and snapshots.

`prslice` is a single Rust binary powered by Tree-sitter that strips provably pure noise, surfaces deterministic high-risk logic changes, maps their **1-hop local blast radius**, and opens a zero-dependency offline review UI or generates a GitHub PR Markdown brief in milliseconds.

---

## Quickstart (30 Seconds)

```bash
# Build from source (single binary, zero runtime dependencies)
cargo install --path crates/cli

# Review current branch against main in your terminal
prslice main..HEAD

# Review staged changes before committing agent-written code
prslice --staged

# Open the embedded offline web review UI on a random local port
prslice main..HEAD --web

# Export a single self-contained offline HTML report (zero server, share with teammates)
prslice main..HEAD --html review.html

# Generate a GitHub PR Review Brief (with Mermaid 1-hop blast-radius graph)
prslice main..HEAD --md

# Focus on medium and high risk changes in either view
prslice main..HEAD --min-risk medium
prslice main..HEAD --md --min-risk high

# CI gate: fail the build if any high-risk hunk is detected
prslice main..HEAD --md --max-high-risk 0

# Structured JSON output for scripts or local agent self-review
prslice main..HEAD --json
```

`--min-risk low|medium|high` filters terminal and Markdown output by hunk.
The first line reports how many hunks are shown out of the full diff. File and
line counts in the filtered view refer only to those hunks. Even `low` omits
unrated noise. Omit the option for the full review. The CI gate always uses
the original report; JSON, HTML and web output cannot be combined with this flag.

---

## Try the 1-Command Reproducible Demo (`1,155 -> 2` lines in `36.6 ms`)

Generate a realistic multi-language AI-agent refactor PR (lockfiles, protobufs, snapshots, Prettier wraps, cross-file move, local rename, doc comments, and **one hidden auth bypass with 3 callers**) and run `prslice` on it yourself:

```bash
python3 scripts/generate_demo_repo.py /tmp/prslice-demo
prslice main..HEAD --repo /tmp/prslice-demo
prslice main..HEAD --repo /tmp/prslice-demo --web
```

**Measured output (`--release`, Ubuntu 24.04 x86_64)**:
- **Noise stripped**: `1,155 -> 2` behavioral lines (**`-99.8%` noise**, 10/11 hunks collapsed across all 5 categories, **0 false-hides**)
- **Landmine surfaced**: `HIGH RISK` on `src/auth/permissions.ts` (`auth_guard_weakened` + `sensitive_path_change`) with **3 verified 1-hop callers** (`workspaces.ts:4`, `admin.ts:4`, `cleanup.ts:4`)
- **Wall-clock time**: **`36.6 ms`** median (`35.0 ms` min) | `--max-high-risk 0` exits **`1`**
- See [docs/DEMO_SCRIPT.md](docs/DEMO_SCRIPT.md) for the full 45-second recording script.

---

## Why Zero LLM?

| Dimension | Raw `git diff` | Cloud AI PR Bots | `prslice` |
| --- | --- | --- | --- |
| **Speed (50-file AST core)** | Instant (unfiltered) | 15–60 seconds | **25.4 ms** |
| **Cost** | \$0 | Paid seats / API tokens | **\$0 forever (MIT)** |
| **Privacy** | Local | Code uploaded to cloud | **100% offline, zero telemetry** |
| **Reproducibility** | Deterministic | Non-deterministic / hallucinations | **100% deterministic AST** |

---

## Measured Benchmarks (`--release`, Ubuntu 24.04 x86_64)

| Metric | Measured Result |
| --- | --- |
| **Single Binary Size** (CLI + 5 Tree-sitter grammars + embedded offline UI) | **6.42 MB** (stripped, thin LTO) |
| **CLI Cold Start** (`prslice --version`, median of 5) | **3.51 ms** |
| **50-File AST Core Engine** (mixed TS/Python/Go/pb.go, in-memory) | **25.39 ms** |
| **50-File End-to-End Git PR** (`484 -> 4` behavioral lines, **-99.2% noise**, 2 high-risk traps + 1-hop callers) | **64.2 ms** median (`63.4 ms` min) |
| **200-File End-to-End Git PR** (`1,978 -> 4` behavioral lines, **-99.8% noise**, 2 high-risk traps + 1-hop callers) | **183.4 ms** median (`174.1 ms` min) |

> End-to-end timings include spawning `git diff` + a single `git cat-file --batch` stream + parallel Tree-sitter AST analysis + 10-rule risk scoring + 1-hop repo caller scan.

---

## The Zero False-Hiding Guarantee

> **If `prslice` cannot mathematically prove a hunk is pure noise, it ALWAYS keeps it visible as `behavioral`.**

Every noise filter is strictly conservative:
1. **Generated / Lockfiles / Snapshots** (`generated`): Lockfiles (`pnpm-lock.yaml`, `package-lock.json`, `Cargo.lock`, `go.sum`, etc.), `*.pb.go`, `*_pb2.py`, `*.snap`, `__snapshots__/`, and `Code generated ... DO NOT EDIT` / `@generated` headers.
2. **AST-Normalized Formatting & Import Reorder** (`formatting`): Compares normalized Tree-sitter token streams (ignores indentation, line wraps, trailing commas, optional JS/TS semicolons outside `for`, and escape-free quote swaps). Side-effect imports (`import "./polyfill"`) are **never** reordered/hidden.
3. **Pure Comments with Pragma Protection** (`comments_only`): Folds doc/comment-only edits while **never hiding** compiler/linter/security pragmas (`//nolint`, `@ts-ignore`, `@ts-expect-error`, `# type: ignore`, `# noqa`, `eslint-disable`, `nosec`, etc.).
4. **1-to-1 Cross-File & Same-File Move Detection** (`moved`): Exact normalized AST token match across deleted and added hunks. If even a single literal changes inside a moved function (e.g. `0.3 -> 0.8`), it stays **`behavioral`**.
5. **Strict Bijective Pure Rename** (`pure_rename`): Identical AST structure where only identifiers change in a 1-to-1 bijection with zero shadowing or partial-rename collisions (`return a + b` -> `return a + a` stays **`behavioral`**).
6. **Syntax Error Fallback**: If Tree-sitter detects any syntax error in a file, all hunks in that file stay **`behavioral`**.

---

## 10 Explainable Deterministic Risk Rules

Only remaining `behavioral` hunks are scored (pure noise always receives `risk_level: "none"`):

| Rule ID | Severity | What It Catches |
| --- | :---: | --- |
| `sql_interpolation` | **High** | SQL query built with `${...}`, Python f-strings, `fmt.Sprintf`, or string `+` |
| `auth_guard_weakened` | **High** | Broadened `\|\|`/`or` auth checks or removed early-return authorization guards |
| `swallowed_error` | **High** | Empty `catch (...) {}`, Python `except: pass`, or Go `_ = ...` replacing `err != nil` |
| `lint_or_type_bypass` | **High** | Newly added `nolint`, `@ts-ignore`, `@ts-expect-error`, `noqa`, `type: ignore`, `nosec` |
| `hardcoded_secret` | **High** | Stripe/AWS key patterns, private key blocks, or hardcoded credential assignments |
| `destructive_db_or_fs_op` | **High** | `DROP TABLE`, `TRUNCATE TABLE`, `rm -rf`, `remove_dir_all`, `shutil.rmtree` |
| `sensitive_path_change` | **Medium** | Behavioral changes in `auth`, `security`, `crypto`, `migration`, `checkout`, `payment`, `.env`, CI workflows |
| `public_signature_changed` | **Medium** | Exported/public function signature or default parameter changes |
| `unsafe_escape_hatch` | **Medium** | Newly introduced `as any`, `: any`, `.unwrap()`, `unsafe {`, `eval(`, `shell=True` |
| `timeout_or_limit_changed` | **Medium** | Numeric changes to `timeout`, `limit`, `max`, `cap`, `discount`, `retry`, `ttl`, `rate` |

### 1-Hop Local Blast Radius
For every modified symbol in a behavioral hunk, `prslice` runs a fast 2-stage scan across your local repository (parallel substring pre-filter + Tree-sitter AST verification that ignores comments, strings, and import lines) to list every direct caller (`file:line` + snippet) and render a Mermaid `flowchart LR` diagram in `--md` mode.

---

## Example `--md` GitHub PR Brief

<details>
<summary>Click to preview actual <code>prslice --md</code> output</summary>

```markdown
## prslice Review Brief

**12 changed lines -> 2 behavioral lines (-83.3% noise)** across 3 file(s) (`+9 -3`).

| Metric | Count |
| --- | ---: |
| High Risk Hunks | 1 |
| Medium Risk Hunks | 0 |
| Behavioral Hunks | 1 |
| Collapsed Noise Hunks | 2 |
| 1-Hop Affected Callers | 2 |

### Risk Highlights

- **[HIGH]** `src/api/checkout.ts` (`@@ -1,3 +1,3 @@`, `+1 -1`)
  - `sql_interpolation`: SQL query uses string interpolation or concatenation instead of parameterized bindings
  - `sensitive_path_change`: behavioral change in sensitive area (`checkout`)
```

</details>

---

## Supported Languages (MVP)

- **Full Tree-sitter AST + Blast Radius**: TypeScript / TSX, JavaScript / JSX, Python, Go, **Rust**
- **All Other Languages**: Graceful fallback (generated/lockfile filtering + risk heuristics; never hides unverified code)

---

## Configuration (`.prslice.toml`, Optional)

`prslice` works zero-config out of the box. If you place a `.prslice.toml` in your repository root (or pass `--config <PATH>`), teams can customize noise paths and risk rules. Unknown keys or invalid rule IDs always fail loudly with a clear error message.

```toml
[noise]
generated_paths = ["**/openapi/*.ts", "src/gen/**"]
ignore_paths = ["docs/auto/**"]

[risk]
disable_rules = ["timeout_or_limit_changed"]
extra_sensitive_paths = ["src/ledger", "contracts/"]

[risk.severity_overrides]
unsafe_escape_hatch = "high"
```

---

## Offline Review UI

Running `prslice --web` starts a zero-dependency local HTTP server bound to `127.0.0.1:<random-port>` with the entire UI embedded inside the single binary (no CDN, no external fonts, no telemetry). Every collapsed noise badge can be clicked to inspect the raw diff.

---

## Development & Verification

```bash
# Run unit tests, 10 golden trap fixtures, HTTP server tests, and 50-file latency benchmark
cargo test --workspace -- --nocapture

# Lint with clippy (zero warnings)
cargo clippy --workspace --all-targets -- -D warnings
```

---

## Contributing

Contributions are welcome — especially new language grammars, risk rules, and adversarial golden trap fixtures. See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup, the Zero False-Hiding rule, and our **Good First Issues** list.

---

## License

[MIT](LICENSE)
