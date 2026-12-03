//! Searching for a value written in free text, through its blind index.
//!
//! The text itself holds references, so `ILIKE` cannot see an address. A
//! search word that is an address (`ada@example.com`, in any case) is looked
//! up by blind index instead: the owner's `pi_values` row says which issue,
//! comment, ... mentions it. Only whole addresses are found: a fragment
//! (`ada@exam`, `example.com`) matches nothing inside an address.

use crate::crypto::SecretKey;

use super::detect::{blind_index, find_all};

/// The blind indexes of the values written in `word` (usually none): what a
/// search for that word looks up.
pub fn indexes(key: &SecretKey, word: &str) -> Vec<Vec<u8>> {
    find_all(word)
        .into_iter()
        .filter_map(|f| blind_index(key, f.kind, &word[f.range]))
        .map(|b| b.to_vec())
        .collect()
}

/// If the whole of `text` (trimmed) is exactly one value: its kind and blind
/// index.
pub fn whole_value(key: &SecretKey, text: &str) -> Option<(&'static str, Vec<u8>)> {
    let text = text.trim();
    let mut found = find_all(text);
    let f = found
        .pop()
        .filter(|f| found.is_empty() && f.range == (0..text.len()))?;
    blind_index(key, f.kind, text).map(|b| (f.kind, b.to_vec()))
}

/// Where the text columns searched by `ILIKE` live: the SQL column (as the
/// search compiler writes it) and the owner of the text it holds.
const TEXT_COLUMNS: &[(&str, &str, &str, &str)] = &[
    ("i.summary", "issues", "i.id", "summary"),
    ("i.description", "issues", "i.id", "description"),
    ("c.body", "comments", "c.id", "body"),
];

/// Whether a column searched as text has an owner here: a test requires this
/// of every column the search fields use, so none escapes the blind index.
pub fn is_searchable_column(column: &str) -> bool {
    TEXT_COLUMNS.iter().any(|(c, ..)| *c == column)
}

/// SQL predicates (OR them) true when a row has the value with the blind
/// index bound at `bidx` (a typed placeholder such as `$3::bytea`) in one of
/// the SQL `columns` (`i.summary`, `c.body`): one `EXISTS` per owner table.
pub fn mentions_in(columns: &[&str], bidx: &str) -> Vec<String> {
    let mut tables: Vec<(&str, &str, Vec<&str>)> = Vec::new();
    for column in columns {
        let Some((_, table, id, owner_column)) = TEXT_COLUMNS.iter().find(|(c, ..)| c == column)
        else {
            continue;
        };
        match tables.iter_mut().find(|(t, ..)| t == table) {
            Some((_, _, cols)) => cols.push(owner_column),
            None => tables.push((table, id, vec![owner_column])),
        }
    }
    tables
        .into_iter()
        .map(|(table, id, cols)| mentions_sql(table, id, &cols, bidx))
        .collect()
}

/// SQL true when the row `id_expr` of `table` has a value with the blind
/// index bound at `bidx` (a typed placeholder such as `$3::bytea`) in one of
/// `columns`. All four are written by code, never by users.
pub fn mentions_sql(table: &str, id_expr: &str, columns: &[&str], bidx: &str) -> String {
    let columns = columns
        .iter()
        .map(|c| format!("'{c}'"))
        .collect::<Vec<_>>()
        .join(", ");
    // One `IN` over two arms, each served by a btree index (a value's own index,
    // an alias index): a plain `IN` the planner can turn into a join (two
    // `EXISTS` joined by `OR` it cannot: it then scans every row), and no OR
    // inside one scan, which would need a bitmap scan, which a restricted search
    // is not allowed (see `search::guard`).
    format!(
        "{id_expr} IN (SELECT CASE WHEN v.owner_table = '{table}' THEN v.owner_id::uuid END
                         FROM pi_values v
                        WHERE v.value_bidx = {bidx} AND v.owner_table = '{table}'
                          AND v.owner_column IN ({columns})
                       UNION ALL
                       SELECT CASE WHEN v.owner_table = '{table}' THEN v.owner_id::uuid END
                         FROM pi_value_aliases a JOIN pi_values v ON v.id = a.value_id
                        WHERE a.alias_bidx = {bidx} AND v.owner_table = '{table}'
                          AND v.owner_column IN ({columns}))"
    )
}
