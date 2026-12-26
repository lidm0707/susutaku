//! modelless — engine-free language kit: English verb corpus + katgpt BPE,
//! plus the engine-free numbers of an agent: run beliefs and card drives.

pub mod belief;
#[path = "chain-gram/mod.rs"]
pub mod chain_gram;
pub mod corpus;
pub mod drive;
pub mod engine;
pub mod policy;
pub mod sentencepiece;
