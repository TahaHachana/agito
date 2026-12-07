//! The recorder: watches a page while a person uses it, and keeps what they did as
//! [`RecordedAction`]s. Ported from Motus's `ActionCaptureEngine`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use agito::{ElementHandle, FileChooser, Page};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::action::{Action, ActionKind, RecordedAction};
use crate::capture::{CaptureOptions, DomEvent, InputStateMachine};
use crate::fingerprint::Fingerprint;
use crate::infer::{InferenceOptions, find_element, infer_selector};

/// The function the injected script reports through.
pub const BINDING_NAME: &str = "__agito_recorder__";

const SCRIPT: &str = include_str!("../js/recorder.js");

/// How the recorder groups input and infers selectors.
#[derive(Debug, Clone, Default)]
pub struct RecorderOptions {
    /// Debounce windows and click thresholds.
    pub capture: CaptureOptions,
    /// Limits on selector inference.
    pub inference: InferenceOptions,
}

/// What reaches the recorder's task, in the order it happened.
enum Input {
    Dom(Box<DomEvent>),
    /// An action the page reported directly rather than through the script.
    Direct(Action),
    FileChooser(FileChooser),
    Stop(oneshot::Sender<()>),
}

/// Records what a person does in a page. Dropping it stops recording.
///
/// ```no_run
/// # async fn example(page: agito::Page) -> agito::Result<()> {
/// use agito_recorder::{Recorder, RecorderOptions, emit_test, EmitOptions};
///
/// let recorder = Recorder::start(&page, RecorderOptions::default()).await?;
/// page.goto("https://example.com").await?;
/// // ... a person uses the page ...
/// let actions = recorder.stop().await;
/// let test = emit_test(&actions, &EmitOptions::default());
/// println!("{}", test.source);
/// # Ok(()) }
/// ```
pub struct Recorder {
    sender: mpsc::UnboundedSender<Input>,
    actions: Arc<Mutex<Vec<RecordedAction>>>,
    active: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Starts recording `page`: what the person does from now on, in this document and the
    /// ones the page goes on to load. Only the main frame is recorded.
    ///
    /// Recording keeps JavaScript dialogs open for the person to answer, rather than
    /// dismissing them, and records the answer. Fails if the page is already being recorded.
    pub async fn start(page: &Page, options: RecorderOptions) -> agito::Result<Recorder> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let active = Arc::new(AtomicBool::new(true));

        let events = sender.clone();
        page.expose_function(BINDING_NAME, move |args| {
            // Sent here, as the call arrives, so events keep the page's order.
            if let Some(payload) = args.into_iter().next()
                && let Ok(event) = serde_json::from_value::<DomEvent>(payload)
            {
                let _ = events.send(Input::Dom(Box::new(event)));
            }
            async { Ok(Value::Null) }
        })
        .await?;
        let script = SCRIPT.replace("__BINDING__", BINDING_NAME);
        page.add_init_script(script.clone()).await?;
        // The current document had no init script run. A page between documents gets it
        // from the init script instead.
        let _ = page.evaluate::<Value>(&script).await;

        let navigations = sender.clone();
        page.on_frame_navigated(move |frame| {
            if frame.is_main() {
                let url = frame.url();
                let _ = navigations.send(Input::Direct(Action {
                    timestamp: now(),
                    page_url: url.clone(),
                    point: None,
                    target_id: None,
                    kind: ActionKind::Navigate { url },
                }));
            }
        });

        // The dialog stays open for the person; its kind is kept until they answer it.
        let dialog_type = Arc::new(Mutex::new(None::<(String, String)>));
        let opened = dialog_type.clone();
        let open = active.clone();
        let dialog_page = page.clone();
        page.on_dialog(move |dialog| {
            *opened.lock().unwrap() = Some((dialog.kind.clone(), dialog_page.url()));
            let recording = open.load(Ordering::SeqCst);
            async move {
                // Once recording stops, dialogs are dismissed as they are without a handler.
                if !recording {
                    let _ = dialog.dismiss().await;
                }
            }
        });
        let answers = sender.clone();
        page.on_dialog_closed(move |outcome| {
            let Some((kind, page_url)) = dialog_type.lock().unwrap().take() else {
                return;
            };
            let prompt_text =
                (kind == "prompt" && outcome.accepted).then(|| outcome.user_input.clone());
            let _ = answers.send(Input::Direct(Action {
                timestamp: now(),
                page_url,
                point: None,
                target_id: None,
                kind: ActionKind::Dialog {
                    dialog_type: kind,
                    accepted: outcome.accepted,
                    prompt_text,
                },
            }));
        });

        let choosers = sender.clone();
        page.on_file_chooser(move |chooser| {
            let _ = choosers.send(Input::FileChooser(chooser));
            async {}
        });

        let actions = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(run(
            page.clone(),
            options,
            receiver,
            actions.clone(),
            active.clone(),
        ));
        Ok(Recorder {
            sender,
            actions,
            active,
            task: Some(task),
        })
    }

    /// What has been recorded so far. Actions still being grouped (typing that has not
    /// paused yet) are not in it.
    pub fn actions(&self) -> Vec<RecordedAction> {
        self.actions.lock().unwrap().clone()
    }

    /// Stops recording and returns everything recorded, typing still pending included.
    pub async fn stop(mut self) -> Vec<RecordedAction> {
        self.active.store(false, Ordering::SeqCst);
        let (done, stopped) = oneshot::channel();
        if self.sender.send(Input::Stop(done)).is_ok() {
            let _ = stopped.await;
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
        self.actions()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.active.store(false, Ordering::SeqCst);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

async fn run(
    page: Page,
    options: RecorderOptions,
    mut receiver: mpsc::UnboundedReceiver<Input>,
    actions: Arc<Mutex<Vec<RecordedAction>>>,
    active: Arc<AtomicBool>,
) {
    let mut machine = InputStateMachine::new(options.capture.clone());
    let mut resolver = Resolver {
        page,
        inference: options.inference,
        actions,
        known: HashMap::new(),
    };
    loop {
        let wait = machine
            .next_deadline()
            .map(|d| Duration::from_millis(d.saturating_sub(now())));
        let input = match wait {
            Some(wait) => match tokio::time::timeout(wait, receiver.recv()).await {
                Ok(input) => input,
                Err(_) => {
                    for action in machine.expire(now()) {
                        resolver.resolve(action, None).await;
                    }
                    continue;
                }
            },
            None => receiver.recv().await,
        };
        match input {
            Some(Input::Dom(event)) => {
                resolver.learn(&event).await;
                for action in machine.process(*event, now()) {
                    resolver.resolve(action, None).await;
                }
            }
            Some(Input::Direct(action)) => {
                // Typing and scrolling still pending happened before this.
                for pending in machine.expire(u64::MAX) {
                    resolver.resolve(pending, None).await;
                }
                resolver.resolve(action, None).await;
            }
            Some(Input::FileChooser(chooser)) => {
                for pending in machine.expire(u64::MAX) {
                    resolver.resolve(pending, None).await;
                }
                let element = chooser.element().await.ok();
                let action = Action {
                    timestamp: now(),
                    page_url: chooser.page().url(),
                    point: None,
                    target_id: None,
                    kind: ActionKind::Upload,
                };
                resolver.resolve(action, element).await;
            }
            Some(Input::Stop(done)) => {
                for action in machine.flush() {
                    resolver.resolve(action, None).await;
                }
                active.store(false, Ordering::SeqCst);
                let _ = done.send(());
                return;
            }
            None => return,
        }
    }
}

/// A selector and fingerprint found for an element ahead of the action on it.
struct Known {
    selector: Option<String>,
    fingerprint: Option<Fingerprint>,
}

struct Resolver {
    page: Page,
    inference: InferenceOptions,
    actions: Arc<Mutex<Vec<RecordedAction>>>,
    /// By the injected script's element number, for the current document.
    known: HashMap<u64, Known>,
}

impl Resolver {
    /// Infers the selector for an event's element as soon as the event arrives, before the
    /// action it starts is complete. A click on a link or a submit button completes with
    /// the mouse's release, and the page may have left the document by the time the
    /// recorder hears of it; the press came first, while the element was still there.
    async fn learn(&mut self, event: &DomEvent) {
        if !matches!(event.kind.as_str(), "mousedown" | "input" | "change") {
            return;
        }
        let Some(id) = event.target_id else {
            return;
        };
        if self.known.contains_key(&id) {
            return;
        }
        let Some(element) = find_element(&self.page, Some(id), None).await else {
            return;
        };
        let known = Known {
            selector: infer_selector(&self.page, &element, &self.inference).await,
            fingerprint: Fingerprint::of(&element).await,
        };
        self.known.insert(id, known);
    }

    /// Finds a selector for the action's element, if it has one, and keeps the action.
    async fn resolve(&mut self, action: Action, element: Option<ElementHandle>) {
        if matches!(action.kind, ActionKind::Navigate { .. }) {
            // A new document numbers its elements afresh.
            self.known.clear();
        }
        let known = action
            .target_id
            .and_then(|id| self.known.get(&id))
            .filter(|k| k.selector.is_some());
        let recorded = if let (true, Some(known)) = (element.is_none(), known) {
            RecordedAction {
                selector: known.selector.clone(),
                fingerprint: known.fingerprint.clone(),
                action,
            }
        } else if action.kind.needs_selector() {
            let element = match element {
                Some(element) => Some(element),
                None => self.element_of(&action).await,
            };
            match element {
                Some(element) => RecordedAction {
                    selector: infer_selector(&self.page, &element, &self.inference).await,
                    fingerprint: Fingerprint::of(&element).await,
                    action,
                },
                None => RecordedAction::without_selector(action),
            }
        } else {
            RecordedAction::without_selector(action)
        };
        self.actions.lock().unwrap().push(recorded);
    }

    async fn element_of(&self, action: &Action) -> Option<ElementHandle> {
        // Once the page has moved on to another document, whatever is at the action's point
        // now is not what the person clicked.
        let point = (self.page.url() == action.page_url)
            .then_some(action.point)
            .flatten();
        find_element(&self.page, action.target_id, point).await
    }
}
