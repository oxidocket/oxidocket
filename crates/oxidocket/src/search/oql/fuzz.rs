// SPDX-License-Identifier: MPL-2.0

//! Fuzz the OQL front end with random input: lexing, parsing, compiling and
//! autocomplete must never panic, whatever the text and cursor position.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::{compile, lexer, parser, suggest};
use crate::crypto::SecretKey;

/// A small deterministic PRNG (xorshift64*), so failures are reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % (n as u64)).unwrap_or(0)
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

/// Pieces that make near-valid queries, so the fuzzer reaches deep states.
const PIECES: &[&str] = &[
    "project",
    "status",
    "assignee",
    "label",
    "created",
    "due",
    "priority",
    "key",
    "parent",
    "text",
    "watcher",
    "estimate",
    "category",
    "type",
    "resolved",
    "stauts",
    "sprint",
    "=",
    "!=",
    "~",
    "!~",
    ">",
    ">=",
    "<",
    "<=",
    "==",
    "<>",
    "!",
    "IN",
    "NOT",
    "IS",
    "EMPTY",
    "NULL",
    "AND",
    "OR",
    "ORDER",
    "BY",
    "ASC",
    "DESC",
    "(",
    ")",
    ",",
    "me()",
    "now()",
    "startOfWeek(-1w)",
    "endOfMonth(",
    "currentSprint()",
    "f(f(f(",
    "-7d",
    "+2w",
    "-99999999999999999999d",
    "-1y",
    "2026-01-15",
    "\"2026-01-15 10:00\"",
    "OXI-1",
    "OXI-0",
    "\"In Progress\"",
    "'it\\'s'",
    "\"",
    "'",
    "\\",
    "é",
    "🦀",
    "\u{0}",
    "\t",
    "\n",
    "0",
    "-0",
    "1e309",
    "NaN",
    "inf",
    "9223372036854775808",
    "00000000-0000-0000-0000-000000000000",
    "x'); DROP TABLE issues; --",
    "%",
    "_",
    ";",
];

const ALPHABET: &[char] = &[
    'a', 'Z', '0', '9', ' ', '(', ')', ',', '=', '!', '~', '<', '>', '"', '\'', '\\', '-', '+',
    '_', '%', 'é', '🦀', '\u{0}', '\u{7f}', '\n', 'I', 'N', 'O', 'R', 'D', 'y', 'M', 'w', 'd', 'h',
    'm',
];

fn exercise(input: &str) {
    let ctx = compile::Ctx {
        now: DateTime::<Utc>::MAX_UTC,
        ..compile::Ctx::new(Uuid::nil(), &SecretKey::from_bytes([0; 32]))
    };
    let _ = lexer::tokenize(input, false);
    let _ = lexer::tokenize(input, true);
    if let Ok(q) = parser::parse(input) {
        let mut sql = compile::Sql::new(ctx.user_id);
        let _ = compile::compile(&q, &ctx, &mut sql);
    }
    let _ = compile::check(
        input,
        &compile::Ctx {
            now: DateTime::<Utc>::MIN_UTC,
            ..ctx.clone()
        },
    );
    let len = input.chars().count();
    for cursor in [0, len / 2, len, len + 5] {
        let c = suggest::analyze(input, cursor);
        assert!(
            c.start <= c.end && c.end <= len,
            "{input:?} @ {cursor}: {c:?}"
        );
        let _ = suggest::static_suggestions(&c);
    }
    if let Err(e) = compile::check(input, &ctx) {
        assert!(e.position <= len.max(lexer::MAX_LEN), "{input:?}: {e:?}");
        assert_ne!(e.message, "");
    }
}

#[test]
fn random_characters_never_panic() {
    let mut rng = Rng(0x5EED_0001);
    for _ in 0..3000 {
        let len = rng.below(40);
        let input: String = (0..len)
            .map(|_| ALPHABET[rng.below(ALPHABET.len())])
            .collect();
        exercise(&input);
    }
}

#[test]
fn random_token_soup_never_panics() {
    let mut rng = Rng(0x5EED_0002);
    for _ in 0..5000 {
        let n = rng.below(14);
        let input: Vec<&str> = (0..n).map(|_| rng.pick(PIECES)).collect();
        let sep = if rng.below(4) == 0 { "" } else { " " };
        exercise(&input.join(sep));
    }
}

#[test]
fn mutated_valid_queries_never_panic() {
    let seeds = [
        "project = OXI AND status IN (\"In Progress\", Done) ORDER BY priority DESC, key",
        "assignee = me() AND created >= startOfWeek(-1w) AND label NOT IN (ui, api)",
        "\"login timeout\" OR (due < endOfMonth() AND resolved IS EMPTY)",
        "parent = OXI-1 AND watcher != currentUser() AND estimate > 2.5 ORDER BY due ASC",
    ];
    let mut rng = Rng(0x5EED_0003);
    for _ in 0..4000 {
        let mut chars: Vec<char> = seeds[rng.below(seeds.len())].chars().collect();
        for _ in 0..=rng.below(4) {
            let at = rng.below(chars.len() + 1);
            match rng.below(3) {
                0 if at < chars.len() => {
                    chars.remove(at);
                }
                1 => chars.insert(at, ALPHABET[rng.below(ALPHABET.len())]),
                _ => chars.truncate(at),
            }
        }
        exercise(&chars.into_iter().collect::<String>());
    }
}

#[test]
fn pathological_inputs_never_panic() {
    for input in [
        "(".repeat(10_000),
        ")".repeat(10_000),
        "NOT ".repeat(5_000),
        format!("created > {}", "f(".repeat(5_000)),
        "\"".repeat(9_999),
        "a".repeat(100_000),
        format!("label IN ({})", "x,".repeat(10_000)),
        "a = 1 AND ".repeat(1_000),
    ] {
        exercise(&input);
    }
}
