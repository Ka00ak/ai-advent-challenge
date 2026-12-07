//! День 23 — реранкинг, фильтрация, лексический поиск и query rewrite.
//!
//! Четыре варианта retrieval сравниваются на 10 вопросах и двух индексах.

pub mod bench;
pub mod checks;
pub mod chunking;
pub mod corpus;
pub mod embedding;
pub mod index;
pub mod llm;
pub mod llm_log;
pub mod report;
pub mod retrieval;
pub mod server;
