// SPDX-License-Identifier: MPL-2.0

//! Cross-pod coordination. Postgres is the default (and only required)
//! backend: LISTEN/NOTIFY for events, `SKIP LOCKED` for jobs, advisory locks
//! for singletons. This keeps a Kubernetes deployment to two moving parts.
//! A Redis backend can be slotted in behind [`events::Events`] when
//! `OXIDOCKET_REDIS_URL` is set, without changing callers.

pub mod events;
pub mod jobs;
pub mod lock;
pub mod shutdown;
