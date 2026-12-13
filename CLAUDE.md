# OxiDocket

Open-source project management. Built in Rust.

## Development Rules

- Write the failing test first. Reuse existing code; do not duplicate it.
- Follow the security rules in `docs/ARCHITECTURE.md` (Principles, item 3).
- Add only crates and npm packages that were published at least 7 days ago.
- Before changing code, read `docs/ARCHITECTURE.md`. It defines the conventions, migration number ranges, auth rules and test rules.
- Run `ruby scripts/check.rb` before every commit. It must pass (fmt, clippy, tests, UI build, age gate).
- Stage files by explicit path. Never run `git add -A` or `git add .`.
