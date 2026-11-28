//! Dictation: a double-tapped key records speech, a local model recognizes
//! it, the mode's prompt corrects or translates it, and the text is pasted.

pub mod mode;
#[allow(dead_code)] // wired to the key listener in the next task
pub mod trigger;
