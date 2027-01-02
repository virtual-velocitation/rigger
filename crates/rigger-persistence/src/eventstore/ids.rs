//! The ids the stores give.

/// An id no other event, run or message has.
pub(super) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
