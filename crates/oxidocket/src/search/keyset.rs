// SPDX-License-Identifier: MPL-2.0

//! Keyset pagination over an arbitrary `ORDER BY`.
//!
//! The order is a list of components (some descending, some nullable) plus
//! `i.id` as the final tie-breaker, so every row has a unique position. A
//! cursor holds the last row's value of every component. Row-value
//! comparison (`(a, b) > (x, y)`) cannot express mixed directions or NULLs,
//! so the "after the cursor" predicate is the expanded form:
//!
//! ```text
//! after(k0) OR (eq(k0) AND after(k1)) OR (eq(k0) AND eq(k1) AND after(k2)) ...
//! ```
//!
//! where NULLs sort last ascending and first descending (Postgres' default),
//! and the shape of `eq`/`after` for a NULL cursor value is chosen when the
//! SQL is built. Values are always bound parameters.

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use uuid::Uuid;

use super::oql::{
    compile::{OrderPart, Param, Sql},
    fields::SortType,
};

/// The opaque cursor's content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cursor {
    /// The order the cursor belongs to (`Plan::order_id`).
    pub o: String,
    /// One value per order component, then the issue id.
    pub k: Vec<Json>,
}

/// The `ORDER BY` list, ending with the id tie-breaker.
pub fn order_by(order: &[OrderPart]) -> String {
    order
        .iter()
        .enumerate()
        .map(|(n, o)| {
            if o.descending {
                format!("k{n} DESC NULLS FIRST")
            } else {
                format!("k{n} ASC NULLS LAST")
            }
        })
        .chain(std::iter::once("i.id ASC".to_owned()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The select-list expressions of the order components (`... AS k0`, ...).
pub fn select_list(order: &[OrderPart]) -> String {
    order
        .iter()
        .enumerate()
        .map(|(n, o)| {
            let cast = match o.part.ty {
                SortType::Int => "::int8",
                _ => "",
            };
            format!("({}){cast} AS k{n}", o.part.sql)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A sort value read back from a row.
#[derive(Debug, Clone, PartialEq)]
pub enum SortValue {
    Null,
    Text(String),
    Int(i64),
    Float(f64),
    Timestamp(DateTime<Utc>),
    Date(NaiveDate),
}

impl SortValue {
    fn to_json(&self) -> Json {
        match self {
            Self::Null => Json::Null,
            Self::Text(s) => Json::String(s.clone()),
            Self::Int(n) => Json::from(*n),
            // As text: JSON numbers would not round-trip every f64 exactly.
            Self::Float(f) => Json::String(f.to_string()),
            Self::Timestamp(t) => Json::String(t.to_rfc3339_opts(SecondsFormat::Micros, true)),
            Self::Date(d) => Json::String(d.to_string()),
        }
    }

    /// Decode a cursor value of the given type (`None` if malformed).
    fn from_json(ty: SortType, nullable: bool, v: &Json) -> Option<Option<Param>> {
        if v.is_null() {
            return nullable.then_some(None);
        }
        let s = v.as_str();
        Some(Some(match ty {
            // Postgres text cannot hold NUL: such a cursor is malformed.
            SortType::Text => Param::Text(s.filter(|s| !s.contains('\0'))?.to_owned()),
            SortType::Int => Param::Int(v.as_i64()?),
            SortType::Float => Param::Float(s?.parse().ok().filter(|f: &f64| f.is_finite())?),
            SortType::Timestamp => {
                Param::Timestamp(DateTime::parse_from_rfc3339(s?).ok()?.with_timezone(&Utc))
            }
            SortType::Date => Param::Date(s?.parse().ok()?),
        }))
    }
}

/// The cursor after a row with these sort values and id.
pub fn cursor_of(order_id: &str, values: &[SortValue], id: Uuid) -> Cursor {
    Cursor {
        o: order_id.to_owned(),
        k: values
            .iter()
            .map(SortValue::to_json)
            .chain(std::iter::once(Json::String(id.to_string())))
            .collect(),
    }
}

/// The predicate selecting rows after `cursor`, binding its values into
/// `sql`. `None` when the cursor does not belong to this order or is
/// malformed (a 422 for the caller, never a database error).
pub fn after(
    order: &[OrderPart],
    order_id: &str,
    cursor: &Cursor,
    sql: &mut Sql,
) -> Option<String> {
    if cursor.o != order_id || cursor.k.len() != order.len() + 1 {
        return None;
    }
    let mut values = Vec::with_capacity(order.len());
    for (o, v) in order.iter().zip(&cursor.k) {
        values.push(SortValue::from_json(o.part.ty, o.part.nullable, v)?);
    }
    let id = Uuid::try_parse(cursor.k.last()?.as_str()?).ok()?;
    // (expression, descending, nullable, bound value or None for NULL)
    let mut parts: Vec<(String, bool, bool, Option<String>)> = order
        .iter()
        .zip(values)
        .map(|(o, v)| {
            (
                format!("({})", o.part.sql),
                o.descending,
                o.part.nullable,
                v.map(|p| sql.bind(p)),
            )
        })
        .collect();
    parts.push((
        "i.id".to_owned(),
        false,
        false,
        Some(sql.bind(Param::Uuid(id))),
    ));
    let mut alternatives = Vec::new();
    let mut equal: Vec<String> = Vec::new();
    for (e, desc, nullable, value) in &parts {
        let (eq, gt) = match value {
            Some(v) => {
                let cmp = if *desc { "<" } else { ">" };
                let gt = if *nullable && !desc {
                    format!("({e} {cmp} {v} OR {e} IS NULL)")
                } else {
                    format!("{e} {cmp} {v}")
                };
                (format!("{e} = {v}"), Some(gt))
            }
            None => (
                format!("{e} IS NULL"),
                desc.then(|| format!("{e} IS NOT NULL")),
            ),
        };
        if let Some(gt) = gt {
            let mut terms = equal.clone();
            terms.push(gt);
            alternatives.push(format!("({})", terms.join(" AND ")));
        }
        equal.push(eq);
    }
    Some(if alternatives.is_empty() {
        "false".to_owned()
    } else {
        format!("({})", alternatives.join(" OR "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::oql::fields::SortPart;

    fn part(sql: &'static str, ty: SortType, nullable: bool, descending: bool) -> OrderPart {
        OrderPart {
            part: SortPart { sql, ty, nullable },
            descending,
        }
    }

    #[test]
    fn builds_order_by_and_select_list() {
        let order = [
            part("a.display_name", SortType::Text, true, false),
            part("x", SortType::Int, false, true),
        ];
        assert_eq!(
            order_by(&order),
            "k0 ASC NULLS LAST, k1 DESC NULLS FIRST, i.id ASC"
        );
        assert_eq!(
            select_list(&order),
            "(a.display_name) AS k0, (x)::int8 AS k1"
        );
    }

    #[test]
    fn cursors_round_trip_every_type() {
        let order = [
            part("t", SortType::Text, false, false),
            part("n", SortType::Int, false, false),
            part("f", SortType::Float, true, false),
            part("ts", SortType::Timestamp, false, true),
            part("d", SortType::Date, true, false),
        ];
        let ts = DateTime::parse_from_rfc3339("2026-01-02T03:04:05.123456Z")
            .expect("ts")
            .with_timezone(&Utc);
        let id = Uuid::now_v7();
        let values = [
            SortValue::Text("b".into()),
            SortValue::Int(7),
            SortValue::Float(0.1 + 0.2),
            SortValue::Timestamp(ts),
            SortValue::Null,
        ];
        let c = cursor_of("o", &values, id);
        let mut sql = Sql::new(Uuid::nil());
        let pred = after(&order, "o", &c, &mut sql).expect("valid");
        assert_eq!(
            sql.params[1..],
            [
                Param::Text("b".into()),
                Param::Int(7),
                Param::Float(0.1 + 0.2),
                Param::Timestamp(ts),
                Param::Uuid(id)
            ]
        );
        // Date is NULL, ascending (NULLS LAST): nothing sorts after it except by id.
        assert!(pred.contains("(d) IS NULL AND i.id > $6::uuid"), "{pred}");
    }

    #[test]
    fn rejects_foreign_or_malformed_cursors() {
        let order = [part("n", SortType::Int, false, false)];
        let mut sql = Sql::new(Uuid::nil());
        let good = cursor_of("o", &[SortValue::Int(1)], Uuid::nil());
        assert!(after(&order, "other", &good, &mut sql).is_none());
        for k in [
            vec![Json::from("x"), Json::from(Uuid::nil().to_string())],
            vec![Json::Null, Json::from(Uuid::nil().to_string())],
            vec![Json::from(1), Json::from("not-a-uuid")],
            vec![Json::from(1)],
        ] {
            assert!(after(&order, "o", &Cursor { o: "o".into(), k }, &mut sql).is_none());
        }
    }

    #[test]
    fn expands_mixed_directions_and_nulls() {
        let order = [
            part("a", SortType::Text, true, true),
            part("b", SortType::Int, false, false),
        ];
        let mut sql = Sql::new(Uuid::nil());
        let c = cursor_of("o", &[SortValue::Null, SortValue::Int(3)], Uuid::nil());
        assert_eq!(
            after(&order, "o", &c, &mut sql).expect("ok"),
            "(((a) IS NOT NULL) OR ((a) IS NULL AND (b) > $2::int8) OR ((a) IS NULL AND (b) = $2::int8 AND i.id > $3::uuid))"
        );
    }
}
