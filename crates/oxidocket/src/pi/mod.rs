// SPDX-License-Identifier: MPL-2.0

//! Personal information in free text.
//!
//! Issue descriptions, comments and other free text are full of email
//! addresses that people paste in. The product rule is that personal
//! information is encrypted by the application at rest, so free text is not
//! stored as written: at write time every address is found ([`detect`]),
//! sealed into the `pi_values` table, and replaced in the text by a
//! reference ([`reference`]). At read time the references are interpolated
//! back ([`Batch`]). Deleting a value (the right to be forgotten,
//! [`admin`]) makes every reference to it read `[removed]`.
//!
//! * **Writing**: [`tokenise`] (one text), [`tokenise_in_place`] (several
//!   texts of one owner), [`tokenise_json`] (history values),
//!   [`tokenise_new_batch`] (imports). Never store a free-text column
//!   without it; the classification in `crate::pii` says which columns are
//!   tokenised, and a test fails for one that is not.
//! * **Reading**: collect every text of a response in a [`Batch`] and
//!   [`resolve`](Batch::resolve) it: one query per response, never per text.
//! * **Reading without signing on**: [`hide`], which asks for no value.
//! * **Diagnostics** that must never carry personal data and need nothing
//!   recovered (job errors, audit copies of a title) use [`redact`].
//! * **Ownership**: each owning row and column owns its values: editing
//!   reuses them, deleting the row deletes them (a trigger in migration
//!   0902). A reference only resolves for the owner it was written for, so a
//!   reference copied to another row shows `[removed]`.
//! * **Search**: an address typed whole is found through the blind index
//!   ([`search`]); the rest of the text is searched as before. Substrings of
//!   an address are not searchable.
//!
//! Not detected (documented gaps): obfuscated forms ("ada at example dot
//! com"), addresses split across Markdown formatting or encoded, full-width
//! `@`, and kinds other than email until a detector is added to
//! [`detect::DETECTORS`].

pub mod admin;
pub mod detect;
pub mod reference;
pub mod search;
mod store;

pub use detect::{is_word, redact, says_more};
pub use store::{
    Batch, Known, MAX_VALUES, Mode, Owner, REMOVED, Scope, Slot, hide, holds_values, redact_json,
    scrub_json, tokenise, tokenise_in_place, tokenise_json, tokenise_json_new_batch,
    tokenise_new_batch,
};
