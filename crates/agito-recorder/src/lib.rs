//! # agito-recorder
//!
//! Records what a person does in a browser and writes it as an agito test. This is the
//! library behind `agito record`; most people use the command.
//!
//! - [`Recorder`] watches a [`Page`](agito::Page): a script in the page reports clicks,
//!   typing, key presses, selections and scrolling, and the recorder groups them into
//!   [`Action`]s and finds a selector for each element.
//! - [`emit_test`] writes the actions as an `#[agito::test]` function.
//! - [`SelectorManifest`] lists the locators in the generated code with a [`Fingerprint`]
//!   of each element, for `agito check-selectors`.
//!
//! Selectors come from the context's selector strategies in priority order, plugins'
//! included: see [`infer_selector`].
//!
//! A port of Motus's recorder.

#![warn(missing_docs)]

mod action;
pub mod capture;
mod emit;
mod fingerprint;
mod infer;
mod manifest;
mod recorder;

pub use action::{Action, ActionKind, Button, RecordedAction};
pub use capture::CaptureOptions;
pub use emit::{EmitOptions, EmitResult, EmittedLocator, emit_test};
pub use fingerprint::Fingerprint;
pub use infer::{InferenceOptions, infer_selector};
pub use manifest::{MANIFEST_VERSION, SelectorEntry, SelectorManifest, manifest_path_for};
pub use recorder::{BINDING_NAME, Recorder, RecorderOptions};
