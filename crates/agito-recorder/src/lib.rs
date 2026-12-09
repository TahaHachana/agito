//! # agito-recorder
//!
//! Records what a person does in a browser and writes it as an agito test. This is the
//! library behind `agito record`; most people use the command.
//!
//! - [`Recorder`] watches a [`Page`](agito::Page): a script in the page reports clicks,
//!   typing, key presses, selections and scrolling, and the recorder groups them into
//!   [`Action`]s and finds a selector for each element.
//! - [`emit_test`] writes the actions as an `#[agito::test]` function.
//! - [`analyze_page`] finds the interactive elements of a live page, with a selector and a
//!   method name for each, and [`emit_page_object`] writes them as a page object: a struct
//!   with a [`Locator`](agito::Locator) method per element and a method per form. This is
//!   `agito codegen`.
//! - [`SelectorManifest`] lists the locators in the generated code with a [`Fingerprint`]
//!   of each element, for `agito check-selectors`.
//! - [`check`] finds the locator calls in a test suite, checks them against live pages, and
//!   repairs those that broke, with the manifests' fingerprints. This is
//!   `agito check-selectors`.
//!
//! Selectors come from the context's selector strategies in priority order, plugins'
//! included: see [`infer_selector`].
//!
//! A port of Motus's recorder, page-object generator and selector checker.

#![warn(missing_docs)]

mod action;
mod analysis;
pub mod capture;
pub mod check;
mod emit;
mod fingerprint;
mod infer;
mod manifest;
mod names;
mod pom;
mod recorder;

pub use action::{Action, ActionKind, Button, RecordedAction};
pub use analysis::{AnalysisOptions, DiscoveredElement, PageElement, analyze_page};
pub use capture::CaptureOptions;
pub use emit::{EmitOptions, EmitResult, EmittedLocator, emit_test};
pub use fingerprint::Fingerprint;
pub use infer::{InferenceOptions, infer_selector};
pub use manifest::{MANIFEST_VERSION, SelectorEntry, SelectorManifest, manifest_path_for};
pub use names::{page_object_file_name, page_struct_name};
pub use pom::{PageObjectOptions, emit_page_object};
pub use recorder::{BINDING_NAME, Recorder, RecorderOptions};
