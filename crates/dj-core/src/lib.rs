//! Core of the DJ engine. Everything a UI or an AI agent can do goes through
//! [`protocol::Command`]; everything observable is in [`protocol::EngineState`].

pub mod analysis;
pub mod buffer;
pub mod deck;
pub mod decode;
pub mod dsp;
pub mod engine;
pub mod library;
pub mod output;
pub mod performance;
pub mod protocol;
pub mod stretch;

pub use engine::{Engine, EngineEvent};
pub use protocol::{Command, CommandResult, DeckId, EngineState, Param};
