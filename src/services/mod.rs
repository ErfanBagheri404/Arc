//! Service layer: OS data providers that publish into `AppState`.
//!
//! Phase 1 ships only the skeleton; each provider lands in its own phase.
//!
//! `actions` / `laya` / `speech` are unwired from the notch loop (Vosk mic +
//! Laya decision model); re-add their `pub mod` lines to restore.

pub mod actions;
pub mod answers;
pub mod audio;
pub mod brightness;
pub mod calendar;
pub mod calendars;
pub mod camera;
pub mod clipboard;
pub mod downloads;
// pub mod laya;   // unwired from the notch loop - see module doc
pub mod localsend;
pub mod media;
pub mod metrics;
pub mod net;
pub mod pet;
pub mod play;
pub mod power;
pub mod processes;
pub mod settings;
pub mod shelf;
pub mod stt;
// pub mod speech; // unwired from the notch loop - see module doc
pub mod status;
pub mod tools;
pub mod tts;
pub mod usage;
pub mod vlm;
pub mod water;
pub mod weather;
