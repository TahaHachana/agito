//! Functions exposed to pages: `window.name(...args)` in the page calls Rust and resolves
//! with what Rust returns. See [`Page::expose_function`](crate::Page::expose_function).
//!
//! One protocol binding, [`BINDING`], carries every call. Each exposed name gets an init
//! script that defines `window[name]` as a function returning a promise; the call goes out
//! as `{name, seq, args}`, and the answer comes back through `deliver(seq, ok, value)`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use agito_protocol::cdp::runtime;
use serde::Deserialize;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::transport::Session;

/// The protocol binding every exposed function calls through.
pub(crate) const BINDING: &str = "__agito_binding__";

type BindingFuture = Pin<Box<dyn Future<Output = Result<Value>> + Send>>;
pub(crate) type BindingFn = Arc<dyn Fn(Vec<Value>) -> BindingFuture + Send + Sync>;

/// Exposed functions, by name.
#[derive(Default)]
pub(crate) struct Bindings {
    functions: Mutex<HashMap<String, BindingFn>>,
}

impl Bindings {
    /// Adds `name`, failing when it is already taken.
    pub(crate) fn add(&self, name: &str, function: BindingFn) -> Result<()> {
        let mut functions = self.functions.lock().unwrap();
        if functions.contains_key(name) {
            return Err(already_exposed(name));
        }
        functions.insert(name.to_owned(), function);
        Ok(())
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.functions.lock().unwrap().contains_key(name)
    }

    pub(crate) fn get(&self, name: &str) -> Option<BindingFn> {
        self.functions.lock().unwrap().get(name).cloned()
    }

    /// The names exposed, in no particular order.
    pub(crate) fn names(&self) -> Vec<String> {
        self.functions.lock().unwrap().keys().cloned().collect()
    }
}

pub(crate) fn already_exposed(name: &str) -> Error {
    Error::invalid_argument(format!("a function named '{name}' is already exposed"))
}

/// Wraps a user function as a [`BindingFn`].
pub(crate) fn boxed<F, Fut>(function: F) -> BindingFn
where
    F: Fn(Vec<Value>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Value>> + Send + 'static,
{
    Arc::new(move |args| Box::pin(function(args)))
}

/// The script that defines `window[name]` in every document.
pub(crate) fn script(name: &str) -> String {
    format!(
        r#"(() => {{
  const name = {name};
  const send = globalThis[{binding}];
  if (typeof send !== 'function') return;
  const state = globalThis.__agito_bindings__ ??= (() => {{
    const pending = new Map();
    let seq = 0;
    return {{
      call(name, args) {{
        return new Promise((resolve, reject) => {{
          const id = ++seq;
          pending.set(id, {{ resolve, reject }});
          send(JSON.stringify({{ name, seq: id, args }}));
        }});
      }},
      deliver(id, ok, value) {{
        const call = pending.get(id);
        if (!call) return;
        pending.delete(id);
        if (ok) call.resolve(value); else call.reject(new Error(value));
      }},
    }};
  }})();
  Object.defineProperty(globalThis, name, {{
    value: (...args) => state.call(name, args),
    configurable: true,
    writable: true,
  }});
}})()"#,
        name = Value::from(name),
        binding = Value::from(BINDING),
    )
}

/// One call, as the page sends it.
#[derive(Deserialize)]
pub(crate) struct Call {
    pub name: String,
    pub seq: u64,
    #[serde(default)]
    pub args: Vec<Value>,
}

impl Call {
    pub(crate) fn parse(payload: &str) -> Option<Call> {
        serde_json::from_str(payload).ok()
    }
}

/// Runs `function` for `call` and hands its result back to the page.
///
/// `function` is called here, before the returned future is spawned, so the calls a page
/// makes reach their functions in the order it made them.
pub(crate) fn dispatch(
    session: Arc<dyn Session>,
    context_id: runtime::ExecutionContextId,
    call: Call,
    function: BindingFn,
) {
    let running = function(call.args);
    tokio::spawn(async move {
        let (ok, value) = match running.await {
            Ok(value) => (true, value),
            Err(e) => (false, Value::from(e.to_string())),
        };
        let expression = format!(
            "globalThis.__agito_bindings__ && globalThis.__agito_bindings__.deliver({}, {ok}, {value})",
            call.seq
        );
        // The document may be gone by now; there is no one left to answer.
        let _ = session
            .send(&runtime::EvaluateParams {
                expression,
                context_id: Some(context_id),
                ..Default::default()
            })
            .await;
    });
}

/// Installs the binding and the scripts for `names` on a session, for documents to come.
pub(crate) async fn install(session: &Arc<dyn Session>, names: &[String]) -> Result<()> {
    session
        .send(&runtime::AddBindingParams {
            name: BINDING.to_owned(),
            ..Default::default()
        })
        .await?;
    for name in names {
        session
            .send(
                &agito_protocol::cdp::page::AddScriptToEvaluateOnNewDocumentParams {
                    source: script(name),
                    ..Default::default()
                },
            )
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_call() {
        let call = Call::parse(r#"{"name":"add","seq":3,"args":[1,2]}"#).unwrap();
        assert_eq!(call.name, "add");
        assert_eq!(call.seq, 3);
        assert_eq!(call.args, vec![Value::from(1), Value::from(2)]);
        assert!(Call::parse("not json").is_none());
    }

    #[test]
    fn a_name_is_exposed_once() {
        let bindings = Bindings::default();
        bindings
            .add("f", boxed(|_| async { Ok(Value::Null) }))
            .unwrap();
        assert!(
            bindings
                .add("f", boxed(|_| async { Ok(Value::Null) }))
                .is_err()
        );
        assert!(bindings.contains("f"));
    }

    #[test]
    fn the_script_quotes_the_name() {
        let s = script("my\"fn");
        assert!(s.contains(r#"const name = "my\"fn";"#));
        assert!(s.contains(r#"globalThis["__agito_binding__"]"#));
    }
}
