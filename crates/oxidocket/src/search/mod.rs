//! Search: the OxiDocket Query Language ([`oql`]), issue search with keyset
//! pagination over any sort order, autocomplete, global quick search and
//! saved filters. Every query is restricted to the projects the caller can
//! see (`project_role_of`, see [`issues::VISIBLE`]).

pub mod oql;
