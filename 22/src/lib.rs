//! День 22 — первый RAG-запрос.
//!
//! Вопрос → поиск релевантных чанков → объединение с вопросом → ответ LLM.
//! Два режима (с RAG и без RAG) сравниваются на 10 контрольных вопросах.

pub mod bench;
pub mod checks;
pub mod chunking;
pub mod corpus;
pub mod embedding;
pub mod index;
pub mod llm;
pub mod llm_log;
pub mod report;
pub mod server;
