# OxiDocket

Open-source project management. Built in Rust.

## Development Rules

- Follow TDD and DRY software engineering principles
- Code must pass the Rust linter
- Security first
- Cargo packages and Javascript libraries must be older than a 7-day age gate for security
- Read `docs/ARCHITECTURE.md` before changing code: conventions, migration ranges, auth, testing
- Quality gate: `ruby scripts/check.rb` must pass before every commit
- Never `git add -A` / `git add .`; stage explicit paths (`prompt.md` is a personal scratch file)
