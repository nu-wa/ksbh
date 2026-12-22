# AGENTS.md

Source of truth for agent instructions in this repo. `.claude/CLAUDE.md` imports this file.

## Workflow for changes

Every change follows these steps in order:

1. **Read**: read and search the relevant code. Free.
2. **Discuss**: state the behavior you will change, the files involved, and how you will verify it.
3. **Validate**: wait for the user to agree to that scope.
4. **Edit/Write**: make only the agreed change.

If the change turns out bigger than the agreed scope, stop and go back to step 2.

Git writes (`add`, `checkout`, `reset`, and similar) are never part of a change. They need the user's explicit request each time. Commits and pushes are the user's job, not Claude's.

## Code style

- Write simple code that a human can review in one pass. Prefer plain functions and direct control flow.
- No single-use helpers. Keep functions and files short.
- Don't add abstractions, traits, or configuration for a single caller.
- No `unwrap()` or `expect()` in Rust code. Handle errors with `?`, `match`, or `let ... else`.
- No functions that have only one caller. Inline the code into the calling function.
- No Rust files over 400 lines. When a file would pass that, split it into a module directory with focused submodules.
- Write code a human can review in one pass: short functions, direct control flow, clear names.
- Order items in a Rust file as: enums, then structs, then `impl` blocks.
- Imports go in three groups, separated by a blank line: `::std` first, then external crates, then `ksbh_*` crates. Use `use ::std::{...}` for std.
- Use only stable kube-runtime APIs. Check feature gates (`#[cfg(feature = ...)]`) in the crate source before using an API.

## Working style

- Delegate large or multi-file investigations to a subagent with a bounded prompt.
- Don't loop. After 2 failed searches, stop and ask.

## Skills

Use the matching skill rather than re-deriving its rules:

| Work | Skill |
|------|-------|
| Rust review for correctness and safety | `rust-review` |
| Lint, async, unsafe, error, file-size rules | `ksbh-code-quality` |
| Apply one approved cleanup or refactor | `cleanup-one`, `refactor-one` |
| Audit changes for bloat or agent-made mess | `codebase-auditor`, `audit-mess` |
| `mise` tasks (run, edit, debug) | `ksbh-mise` |
| `cargo xtask` (build, test, scenarios, CRD generation) | `ksbh-xtask` |
| Read-only investigation | `investigate` |

## Validation

Run the narrowest check that covers an agreed change:

- Rust: `cargo check --manifest-path Cargo.toml` (runs without asking). Add `-p <crate>` to check one crate, for example `-p ksbh-config-providers-kubernetes`.
- CSS: `cargo xtask css`
- Everything: `cargo xtask build`

`mise` builds write output, so confirm before running them.

## Commits

The user commits by hand. Never run `git commit` or `git push`. Stage nothing unless asked, and leave commit messages to the user.

## Hard rules

- Never read secrets: `config.yaml`, `.env`, `*.pem`, `*.key`.
- Never edit generated CSS: `static/css/style.css` in `docs/`, and `crates/ksbh-ui/static/css/style.css`. Edit `shared.css` and rebuild with `cargo xtask css`.
- Use `rg` or the code graph tools, not `find`, `grep -R`, or shell loops over source files.

## Docs site

The docs site is in `docs/` (Dodeca). Run its commands from `docs/`: `ddc serve` to preview, `ddc build` to build. `ddc build` writes output, so confirm first.
