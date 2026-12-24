#!/usr/bin/env python3
"""One-click reproducible demo repository generator for prslice.

Creates a realistic 1,200+ line AI-agent refactor PR containing:
- Generated lockfile / protobuf / snapshot noise
- Pure AST formatting & import-reorder noise
- Pure cross-file function move
- Pure local variable rename
- Pure doc comment edits
- ONE hidden HIGH-RISK auth bypass in `src/auth/permissions.ts` with 3 real 1-hop callers

Usage:
    python3 scripts/generate_demo_repo.py [TARGET_DIR]
"""

import argparse
import shutil
import subprocess
from pathlib import Path


def run_git(repo: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-C", str(repo), *args],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def write(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def build_demo_repo(target: Path) -> None:
    if target.exists():
        shutil.rmtree(target)
    target.mkdir(parents=True)

    run_git(target, "init", "-q", "-b", "main")
    run_git(target, "config", "user.name", "prslice-demo")
    run_git(target, "config", "user.email", "demo@prslice.dev")

    # ------------------------------------------------------------------
    # BASE COMMIT (main)
    # ------------------------------------------------------------------

    # 1. Hidden landmine target: auth permissions + 3 real 1-hop callers
    write(
        target / "src/auth/permissions.ts",
        'export interface Session {\n'
        '  userId: string;\n'
        '  role: "admin" | "member" | "guest";\n'
        '  active: boolean;\n'
        '}\n'
        '\n'
        'export function canDeleteWorkspace(session: Session | null): boolean {\n'
        '  if (!session || !session.active) {\n'
        '    return false;\n'
        '  }\n'
        '  return session.role === "admin";\n'
        '}\n',
    )
    write(
        target / "src/routes/workspaces.ts",
        'import { canDeleteWorkspace, Session } from "../auth/permissions";\n'
        '\n'
        'export function deleteWorkspaceHandler(session: Session | null, workspaceId: string) {\n'
        '  if (!canDeleteWorkspace(session)) {\n'
        '    throw new Error("403 Forbidden");\n'
        '  }\n'
        '  return { deleted: workspaceId };\n'
        '}\n',
    )
    write(
        target / "src/routes/admin.ts",
        'import { canDeleteWorkspace, Session } from "../auth/permissions";\n'
        '\n'
        'export function purgeTenant(session: Session | null, tenantId: string) {\n'
        '  if (!canDeleteWorkspace(session)) {\n'
        '    return { ok: false, reason: "denied" };\n'
        '  }\n'
        '  return { ok: true, tenantId };\n'
        '}\n',
    )
    write(
        target / "src/jobs/cleanup.ts",
        'import { canDeleteWorkspace, Session } from "../auth/permissions";\n'
        '\n'
        'export function scheduleDelete(actor: Session | null, id: string): boolean {\n'
        '  return canDeleteWorkspace(actor) && id.length > 0;\n'
        '}\n',
    )

    # 2. Pure TS formatting noise (~40 functions reformatted from single-line to multi-line)
    invoice_before = []
    invoice_after = []
    for i in range(35):
        invoice_before.append(
            f'export function computeTier{i}(amount: number, rate: number, floor = 0): number {{ return Math.max(Math.round(amount * rate), floor + {i}); }}\n'
        )
        invoice_after.append(
            f'export function computeTier{i}(\n'
            f'  amount: number,\n'
            f'  rate: number,\n'
            f'  floor = 0,\n'
            f'): number {{\n'
            f'  return Math.max(Math.round(amount * rate), floor + {i});\n'
            f'}}\n'
        )
    write(target / "src/billing/invoice.ts", "\n".join(invoice_before))

    # 3. Pure TS import reorder + formatting
    write(
        target / "src/utils/format.ts",
        'import { deleteWorkspaceHandler } from "../routes/workspaces";\n'
        'import { purgeTenant } from "../routes/admin";\n'
        'import { scheduleDelete } from "../jobs/cleanup";\n'
        '\n'
        'export const handlers = [deleteWorkspaceHandler, purgeTenant, scheduleDelete];\n'
        'export function a1() { return 1; }\n'
        'export function a2() { return 2; }\n'
        'export function a3() { return 3; }\n'
        'export function a4() { return 4; }\n'
        'export function a5() { return 5; }\n'
        '\n'
        'export function formatMoney(cents: number, currency = "USD"): string { return `${currency} ${(cents / 100).toFixed(2)}`; }\n',
    )

    # 4. Pure cross-file move (`calculateShipping` moved from legacy.ts -> shipping.ts)
    write(
        target / "src/cart/legacy.ts",
        'export function calculateShipping(weightGrams: number, express: boolean): number {\n'
        '  const base = weightGrams > 1000 ? 1200 : 600;\n'
        '  return express ? base * 2 : base;\n'
        '}\n'
        '\n'
        'export function legacyFlag(): boolean {\n'
        '  return false;\n'
        '}\n',
    )
    write(
        target / "src/billing/shipping.ts",
        'export const DEFAULT_CARRIER = "UPS";\n',
    )

    # 5. Python pure local parameter rename (`raw_amt -> gross_amount`, 6x)
    write(
        target / "app/payout.py",
        'def compute_net_payout(raw_amt: int, fee_bps: int, min_cents: int = 100) -> int:\n'
        '    if raw_amt <= 0:\n'
        '        return 0\n'
        '    if raw_amt < min_cents:\n'
        '        return raw_amt\n'
        '    fee = (raw_amt * fee_bps) // 10_000\n'
        '    return max(raw_amt - fee, 0)\n',
    )

    # 6. Go pure doc comments
    write(
        target / "internal/cache/store.go",
        'package cache\n'
        '\n'
        '// Store caches billing lookups.\n'
        'type Store struct {\n'
        '\tMaxEntries int\n'
        '}\n',
    )

    # 7. Generated lockfile, protobuf, and snapshot churn (~750 changed lines)
    lock_before = ["lockfileVersion: '9.0'\npackages:\n"]
    lock_after = ["lockfileVersion: '9.0'\npackages:\n"]
    for i in range(120):
        lock_before.append(
            f"  pkg-{i}@1.0.{i}:\n    resolution: {{integrity: sha512-oldhash{i:04d}}}\n"
        )
        lock_after.append(
            f"  pkg-{i}@1.1.{i}:\n    resolution: {{integrity: sha512-newhash{i:04d}}}\n"
        )
    write(target / "pnpm-lock.yaml", "".join(lock_before))

    pb_before = ["// Code generated by protoc-gen-go. DO NOT EDIT.\npackage gen\n\n"]
    pb_after = ["// Code generated by protoc-gen-go. DO NOT EDIT.\npackage gen\n\n"]
    for i in range(120):
        pb_before.append(f"type InvoiceItem{i} struct {{ Id string; Amount int64 }}\n")
        pb_after.append(f"type InvoiceItem{i} struct {{ Id string; Amount int64; Currency string }}\n")
    write(target / "gen/billing.pb.go", "".join(pb_before))

    snap_before = ["// Jest Snapshot v1\n"] + [
        f'exports[`checkout card {i}`] = `<div class="card">Item {i}</div>`;\n' for i in range(25)
    ]
    snap_after = ["// Jest Snapshot v1\n"] + [
        f'exports[`checkout card {i}`] = `<div class="card card-v2">Item {i}</div>`;\n' for i in range(25)
    ]
    write(target / "__snapshots__/checkout.snap", "".join(snap_before))

    run_git(target, "add", "-A")
    run_git(target, "commit", "-q", "-m", "chore: initial baseline")

    # ------------------------------------------------------------------
    # PR BRANCH COMMIT (feat/agent-billing-refactor)
    # ------------------------------------------------------------------
    run_git(target, "checkout", "-q", "-b", "feat/agent-billing-refactor")

    # Hidden HIGH-RISK auth bypass (1 line changed inside a 1,200+ line PR!)
    write(
        target / "src/auth/permissions.ts",
        'export interface Session {\n'
        '  userId: string;\n'
        '  role: "admin" | "member" | "guest";\n'
        '  active: boolean;\n'
        '}\n'
        '\n'
        'export function canDeleteWorkspace(session: Session | null): boolean {\n'
        '  if (!session || !session.active) {\n'
        '    return false;\n'
        '  }\n'
        '  return session.role === "admin" || session.role === "member";\n'
        '}\n',
    )

    write(target / "src/billing/invoice.ts", "\n".join(invoice_after))
    write(
        target / "src/utils/format.ts",
        'import { scheduleDelete } from "../jobs/cleanup";\n'
        'import { purgeTenant } from "../routes/admin";\n'
        'import { deleteWorkspaceHandler } from "../routes/workspaces";\n'
        '\n'
        'export const handlers = [deleteWorkspaceHandler, purgeTenant, scheduleDelete];\n'
        'export function a1() { return 1; }\n'
        'export function a2() { return 2; }\n'
        'export function a3() { return 3; }\n'
        'export function a4() { return 4; }\n'
        'export function a5() { return 5; }\n'
        '\n'
        'export function formatMoney(\n'
        '  cents: number,\n'
        "  currency = 'USD',\n"
        '): string {\n'
        '  return `${currency} ${(cents / 100).toFixed(2)}`;\n'
        '}\n',
    )
    write(
        target / "src/cart/legacy.ts",
        'export function legacyFlag(): boolean {\n'
        '  return false;\n'
        '}\n',
    )
    write(
        target / "src/billing/shipping.ts",
        'export const DEFAULT_CARRIER = "UPS";\n'
        '\n'
        'export function calculateShipping(weightGrams: number, express: boolean): number {\n'
        '  const base = weightGrams > 1000 ? 1200 : 600;\n'
        '  return express ? base * 2 : base;\n'
        '}\n',
    )
    write(
        target / "app/payout.py",
        'def compute_net_payout(gross_amount: int, fee_bps: int, min_cents: int = 100) -> int:\n'
        '    if gross_amount <= 0:\n'
        '        return 0\n'
        '    if gross_amount < min_cents:\n'
        '        return gross_amount\n'
        '    fee = (gross_amount * fee_bps) // 10_000\n'
        '    return max(gross_amount - fee, 0)\n',
    )
    write(
        target / "internal/cache/store.go",
        'package cache\n'
        '\n'
        '// Store caches billing lookups in memory for low-latency reads.\n'
        'type Store struct {\n'
        '\tMaxEntries int\n'
        '}\n',
    )
    write(target / "pnpm-lock.yaml", "".join(lock_after))
    write(target / "gen/billing.pb.go", "".join(pb_after))
    write(target / "__snapshots__/checkout.snap", "".join(snap_after))

    run_git(target, "add", "-A")
    run_git(target, "commit", "-q", "-m", "refactor: AI agent billing cleanup and formatting")

    print(f"Demo repository ready at: {target}")
    print("\nTry these commands:")
    print(f"  prslice main..HEAD --repo {target}")
    print(f"  prslice main..HEAD --repo {target} --web")
    print(f"  prslice main..HEAD --repo {target} --md")
    print(f"  prslice main..HEAD --repo {target} --html demo-review.html")
    print(f"  prslice main..HEAD --repo {target} --max-high-risk 0")


def main() -> None:
    parser = argparse.ArgumentParser(description="Generate a reproducible prslice demo repository.")
    parser.add_argument(
        "target",
        nargs="?",
        default="/tmp/prslice-demo",
        help="Destination directory for the demo git repo (default: /tmp/prslice-demo)",
    )
    args = parser.parse_args()
    build_demo_repo(Path(args.target))


if __name__ == "__main__":
    main()
