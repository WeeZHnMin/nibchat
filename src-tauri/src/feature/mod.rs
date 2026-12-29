//! 独立功能模块。和 agent 的模型调用分开：这里放「做什么事」，
//! agent 那边放「怎么和模型说话」。

pub mod memory;
pub mod title;
pub mod translate;
pub mod translate_config;
pub mod skills;
pub mod account;
pub mod cloud;
pub mod chat_recall;
