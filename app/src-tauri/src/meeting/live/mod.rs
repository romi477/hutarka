//! Live transcript of a meeting: the helper's audio cut at pauses,
//! recognized piece by piece and appended to `live.jsonl`.

// Not wired into meetings until the session task of step 06; removed then.
#![allow(dead_code)]

pub mod chunker;
pub mod echo;
pub mod echo_detect;
pub mod journal;
