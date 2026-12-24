//! Paint (stub while layout is brought up).
use crate::tree::Id;
#[derive(Default)]
pub struct State { pub(crate) seen: Vec<bool>, pub(crate) order: Vec<u32>, _p: Vec<Id> }
