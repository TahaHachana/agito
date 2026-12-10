//! Browser contexts: isolated sessions (cookies, storage, cache) holding pages.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use agito_protocol::cdp::{browser as cdp_browser, network, runtime, storage, target};
use tokio::sync::{broadcast, oneshot};

use crate::transport::SessionRegistry;
use serde::{Deserialize, Serialize};

use crate::browser::Browser;
use crate::config;
use crate::error::{Error, ErrorKind, Result};
use crate::files::Download;
use crate::page::{Page, PageInner};
use crate::plugin::{LifecycleHook, PluginHost};
use crate::selectors::SelectorRegistry;

/// The page's origin and local storage, or `null` for an opaque origin.
const READ_LOCAL_STORAGE: &str = "(() => { \
    if (location.origin === 'null') return null; \
    return [location.origin, Object.entries(localStorage)]; })()";

/// Writes `[name, value]` pairs to local storage.
const WRITE_LOCAL_STORAGE: &str =
    "(entries) => { for (const [name, value] of entries) localStorage.setItem(name, value); }";

fn same_site_from_cdp(same_site: network::CookieSameSite) -> Option<crate::storage::SameSite> {
    use crate::storage::SameSite;
    match same_site {
        network::CookieSameSite::Strict => Some(SameSite::Strict),
        network::CookieSameSite::Lax => Some(SameSite::Lax),
        network::CookieSameSite::None => Some(SameSite::None),
        _ => None,
    }
}

fn same_site_to_cdp(same_site: crate::storage::SameSite) -> network::CookieSameSite {
    use crate::storage::SameSite;
    match same_site {
        SameSite::Strict => network::CookieSameSite::Strict,
        SameSite::Lax => network::CookieSameSite::Lax,
        SameSite::None => network::CookieSameSite::None,
    }
}

/// Viewport dimensions in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewport {
    /// Width in CSS pixels.
    pub width: u32,
    /// Height in CSS pixels.
    pub height: u32,
}

/// Light or dark preference reported to `prefers-color-scheme`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorScheme {
    /// Reports `prefers-color-scheme: light`.
    Light,
    /// Reports `prefers-color-scheme: dark`.
    Dark,
    /// Reports `prefers-color-scheme: no-preference`.
    NoPreference,
}

impl ColorScheme {
    fn as_css(self) -> &'static str {
        match self {
            ColorScheme::Light => "light",
            ColorScheme::Dark => "dark",
            ColorScheme::NoPreference => "no-preference",
        }
    }
}

/// A position reported to `navigator.geolocation`.
///
/// Pages only see it once the `geolocation` permission is granted: see
/// [`ContextOptions::permissions`] and [`BrowserContext::grant_permissions`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Geolocation {
    /// Degrees north, from -90 to 90.
    pub latitude: f64,
    /// Degrees east, from -180 to 180.
    pub longitude: f64,
    /// How far off the position may be, in meters; 0 or more.
    pub accuracy: f64,
}

impl Geolocation {
    /// A position with an accuracy of 0 meters.
    pub fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude,
            longitude,
            accuracy: 0.0,
        }
    }

    fn validate(&self) -> Result<()> {
        let check = |name: &str, value: f64, min: f64, max: f64| {
            if value.is_finite() && (min..=max).contains(&value) {
                Ok(())
            } else {
                Err(Error::invalid_argument(format!(
                    "geolocation {name} {value} is out of range; it must be from {min} to {max}"
                )))
            }
        };
        check("latitude", self.latitude, -90.0, 90.0)?;
        check("longitude", self.longitude, -180.0, 180.0)?;
        check("accuracy", self.accuracy, 0.0, f64::MAX)
    }
}

/// A user name and password to answer HTTP authentication (`401` with `WWW-Authenticate`)
/// with. Its [`Debug`] output leaves the password out.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpCredentials {
    /// The user name.
    pub username: String,
    /// The password.
    pub password: String,
    /// Send the credentials only to this origin, such as `https://intranet.test`. Other
    /// origins asking for credentials are refused. `None` sends them to any origin that asks.
    pub origin: Option<String>,
}

impl HttpCredentials {
    /// Credentials sent to any origin that asks.
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
            origin: None,
        }
    }

    /// Sends the credentials only to `origin`, such as `https://intranet.test`.
    pub fn for_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }

    /// Whether these credentials answer a challenge from `url`, a URL or an origin.
    pub(crate) fn applies_to(&self, url: &str) -> bool {
        let Some(origin) = &self.origin else {
            return true;
        };
        match (url::Url::parse(url), url::Url::parse(origin)) {
            (Ok(url), Ok(origin)) => url.origin() == origin.origin(),
            _ => false,
        }
    }
}

impl std::fmt::Debug for HttpCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpCredentials")
            .field("username", &self.username)
            .field("password", &"<hidden>")
            .field("origin", &self.origin)
            .finish()
    }
}

/// How to set up a context. [`Default`] applies `agito.config.json` and `AGITO_*` variables.
#[derive(Debug, Clone)]
pub struct ContextOptions {
    /// `None` leaves the window's own size; the default is 1280x720.
    pub viewport: Option<Viewport>,
    /// The `User-Agent` header and `navigator.userAgent`; the browser's own when `None`.
    pub user_agent: Option<String>,
    /// The locale, such as `fr-FR`: `navigator.language` and `Accept-Language`.
    pub locale: Option<String>,
    /// The timezone, such as `Europe/Paris`; the machine's when `None`.
    pub timezone_id: Option<String>,
    /// What `prefers-color-scheme` reports.
    pub color_scheme: Option<ColorScheme>,
    /// Accept invalid TLS certificates, for test servers.
    pub ignore_https_errors: bool,
    /// Relative URLs passed to `goto` resolve against this.
    pub base_url: Option<String>,
    /// Headers added to every request the context makes.
    pub extra_http_headers: HashMap<String, String>,
    /// A proxy for the context's requests, such as `http://proxy:3128`.
    pub proxy_server: Option<String>,
    /// Default timeout for locator actions.
    pub action_timeout: Duration,
    /// Default timeout for navigations.
    pub navigation_timeout: Duration,
    /// Cookies and local storage to start with, such as a signed-in session saved with
    /// [`BrowserContext::storage_state`].
    pub storage_state: Option<crate::storage::StorageState>,
    /// Record a video of every page into this directory, one `.avi` per page named by its
    /// target id, from when it opens until it closes. See [`Page::start_video`].
    pub record_video: Option<PathBuf>,
    /// Automatic accessibility audits, from the `accessibility` section of
    /// `agito.config.json` by default; off when it has none.
    pub accessibility: crate::accessibility::AccessibilityOptions,
    /// Count code coverage on every page, from when it opens until it closes, and add it up:
    /// [`BrowserContext::coverage`] returns the total. `None` by default; `#[agito::test]`
    /// sets it from the `coverage` section of `agito.config.json`.
    pub coverage: Option<crate::coverage::CoverageOptions>,
    /// Permissions granted to every origin, such as `geolocation` or `notifications`. See
    /// [`BrowserContext::grant_permissions`] for the names.
    pub permissions: Vec<String>,
    /// The position `navigator.geolocation` reports; the machine's own when `None`. Pages see
    /// it only with the `geolocation` permission. [`BrowserContext::set_geolocation`]
    /// changes it.
    pub geolocation: Option<Geolocation>,
    /// Credentials to answer HTTP authentication with. A page whose credentials are refused,
    /// or that are not sent to its origin, gets the `401` response; without credentials at
    /// all the browser fails the navigation (`net::ERR_INVALID_AUTH_CREDENTIALS`). Every
    /// request then goes through request interception, as with a route.
    pub http_credentials: Option<HttpCredentials>,
}

impl Default for ContextOptions {
    fn default() -> Self {
        let c = config::get();
        let viewport = c.context.viewport.as_ref();
        Self {
            viewport: Some(Viewport {
                width: viewport.and_then(|v| v.width).unwrap_or(1280),
                height: viewport.and_then(|v| v.height).unwrap_or(720),
            }),
            user_agent: None,
            locale: c.context.locale.clone(),
            timezone_id: None,
            color_scheme: c.context.color_scheme.as_deref().and_then(|s| match s {
                "light" => Some(ColorScheme::Light),
                "dark" => Some(ColorScheme::Dark),
                "no-preference" => Some(ColorScheme::NoPreference),
                _ => None,
            }),
            ignore_https_errors: c.context.ignore_https_errors.unwrap_or(false),
            base_url: c.context.base_url.clone(),
            extra_http_headers: HashMap::new(),
            proxy_server: None,
            action_timeout: Duration::from_millis(c.locator.timeout.unwrap_or(30_000)),
            navigation_timeout: Duration::from_secs(30),
            storage_state: None,
            record_video: None,
            accessibility: crate::accessibility::AccessibilityOptions::default(),
            coverage: None,
            permissions: Vec::new(),
            geolocation: None,
            http_credentials: None,
        }
    }
}

impl ContextOptions {
    pub(crate) fn color_scheme_css(&self) -> Option<&'static str> {
        self.color_scheme.map(ColorScheme::as_css)
    }

    /// Checks what the browser would otherwise refuse only after the context exists.
    pub(crate) fn validate(&self) -> Result<()> {
        crate::permissions::permission_types(&self.permissions)?;
        if let Some(geolocation) = &self.geolocation {
            geolocation.validate()?;
        }
        Ok(())
    }
}

/// A cookie, as read from or written to a context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    /// The cookie's name.
    pub name: String,
    /// The cookie's value.
    pub value: String,
    /// The domain it is sent to.
    pub domain: Option<String>,
    /// The path it is sent for.
    pub path: Option<String>,
    /// Seconds since the epoch; `None` for a session cookie.
    pub expires: Option<f64>,
    /// Hidden from page scripts (`document.cookie`).
    pub http_only: bool,
    /// Sent over HTTPS only.
    pub secure: bool,
    /// A URL to scope the cookie by, instead of `domain` and `path`.
    pub url: Option<String>,
}

impl Cookie {
    /// A cookie scoped to `url`.
    pub fn new(name: impl Into<String>, value: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            domain: None,
            path: None,
            expires: None,
            http_only: false,
            secure: false,
            url: Some(url.into()),
        }
    }
}

/// An isolated browser session: its own cookies, storage, cache, routes and init scripts, with
/// its own [`ContextOptions`] for every page in it. Cheap to clone.
///
/// ```no_run
/// # async fn example(context: agito::BrowserContext) -> agito::Result<()> {
/// use agito::Cookie;
///
/// context.add_cookies(&[Cookie::new("session", "abc123", "https://shop.test")]).await?;
/// let page = context.new_page().await?;
/// let other = context.new_page().await?; // shares the cookie
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct BrowserContext {
    pub(crate) inner: Arc<ContextInner>,
}

pub(crate) struct ContextInner {
    pub browser: Browser,
    pub id: String,
    /// The browser's own default context, adopted rather than created: closing lets go of it
    /// instead of disposing it, and the user's settings, downloads included, are left alone.
    pub adopted: bool,
    pub options: ContextOptions,
    pub selectors: SelectorRegistry,
    pub hooks: Vec<Arc<dyn LifecycleHook>>,
    pub accessibility_rules: Vec<Arc<dyn crate::accessibility::AccessibilityRule>>,
    /// What automatic audits found, each violation once.
    pub accessibility_found: Arc<Mutex<Vec<crate::accessibility::Violation>>>,
    plugin_host: PluginHost,
    pub init_scripts: Mutex<Vec<String>>,
    /// Functions exposed to every page of the context.
    pub(crate) bindings: crate::bindings::Bindings,
    pub routes: Mutex<Vec<crate::network::RouteEntry>>,
    pages: Mutex<Vec<Weak<PageInner>>>,
    closed: AtomicBool,
    /// Held while `new_page` creates a target, so the attach that follows knows it is claimed.
    creating: tokio::sync::Mutex<()>,
    /// Targets `new_page` created and is waiting for, by target id.
    claims: Mutex<HashMap<String, oneshot::Sender<Result<Page>>>>,
    /// For an adopted context, the tabs that were open when it was adopted: nothing else
    /// asked for them, and pages live only while something holds them.
    held: Mutex<Vec<Page>>,
    /// The trace being recorded, if any.
    pub(crate) tracer: Mutex<Option<Arc<crate::tracing_recorder::Recorder>>>,
    page_events: broadcast::Sender<Page>,
    page_handlers: Mutex<Vec<PageHandler>>,
    /// Where this context's downloads land, named by download id; removed with the context.
    pub download_dir: PathBuf,
    pub downloads: Mutex<HashMap<String, Download>>,
    /// The coverage of the pages counted so far, for [`ContextOptions::coverage`].
    coverage: Mutex<crate::coverage::Coverage>,
    /// The position pages report, from [`ContextOptions::geolocation`] until changed.
    pub(crate) geolocation: Mutex<Option<Geolocation>>,
    /// The permissions granted so far, by origin (`None` for every origin). The browser
    /// replaces an origin's grants each time, so each grant sends all of them.
    granted: Mutex<HashMap<Option<String>, Vec<cdp_browser::PermissionType>>>,
}

impl Drop for ContextInner {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.download_dir);
    }
}

type PageHandler = Arc<dyn Fn(&Page) + Send + Sync>;

/// How long `new_page` waits for its target to attach.
const ATTACH_TIMEOUT: Duration = Duration::from_secs(30);

impl BrowserContext {
    pub(crate) fn from_inner(inner: Arc<ContextInner>) -> Self {
        Self { inner }
    }

    pub(crate) async fn create(
        browser: Browser,
        id: String,
        options: ContextOptions,
    ) -> Result<Self> {
        Self::create_with(browser, id, options, false).await
    }

    pub(crate) async fn create_with(
        browser: Browser,
        id: String,
        options: ContextOptions,
        adopted: bool,
    ) -> Result<Self> {
        let host = PluginHost::load(&browser.inner.plugins).await?;
        let download_dir = crate::files::temp_dir("downloads")?;
        if !adopted {
            let behavior = browser
                .browser_session()
                .send(&cdp_browser::SetDownloadBehaviorParams {
                    behavior: cdp_browser::SetDownloadBehaviorParamsBehavior::AllowAndName,
                    browser_context_id: Some(id.clone()),
                    download_path: Some(download_dir.to_string_lossy().into_owned()),
                    events_enabled: Some(true),
                })
                .await;
            if let Err(e) = behavior {
                let _ = std::fs::remove_dir_all(&download_dir);
                return Err(e);
            }
        }
        let accessibility_found = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = host.hooks();
        if options.accessibility.mode != crate::accessibility::AccessibilityMode::Off {
            hooks.push(Arc::new(crate::accessibility::hook::AuditHook::new(
                options.accessibility.clone(),
                accessibility_found.clone(),
            )));
        }
        let inner = Arc::new(ContextInner {
            browser,
            id,
            adopted,
            selectors: host.selectors(),
            hooks,
            accessibility_rules: host.accessibility_rules(),
            accessibility_found,
            plugin_host: host,
            init_scripts: Mutex::new(Vec::new()),
            bindings: Default::default(),
            routes: Mutex::new(Vec::new()),
            pages: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
            creating: tokio::sync::Mutex::new(()),
            claims: Mutex::new(HashMap::new()),
            held: Mutex::new(Vec::new()),
            tracer: Mutex::new(None),
            page_events: broadcast::channel(64).0,
            page_handlers: Mutex::new(Vec::new()),
            download_dir,
            downloads: Mutex::new(HashMap::new()),
            coverage: Mutex::new(crate::coverage::Coverage::default()),
            geolocation: Mutex::new(options.geolocation),
            granted: Mutex::new(HashMap::new()),
            options,
        });
        Ok(Self { inner })
    }

    /// The browser this context lives in.
    pub fn browser(&self) -> &Browser {
        &self.inner.browser
    }

    /// The protocol's id for this context.
    pub fn id(&self) -> &str {
        &self.inner.id
    }

    /// The options the context was created with.
    pub fn options(&self) -> &ContextOptions {
        &self.inner.options
    }

    /// Opens a new page in this context.
    pub async fn new_page(&self) -> Result<Page> {
        let browser_session = self.inner.browser.browser_session();
        let (tx, rx) = oneshot::channel();
        let target_id = {
            let _gate = self.inner.creating.lock().await;
            let created = browser_session
                .send(&target::CreateTargetParams {
                    url: "about:blank".into(),
                    browser_context_id: Some(self.inner.id.clone()),
                    // Each page gets its own window, so opening a page never hides another: a
                    // background tab does not render, and input sent to it stalls.
                    new_window: Some(true),
                    ..Default::default()
                })
                .await?;
            self.inner
                .claims
                .lock()
                .unwrap()
                .insert(created.target_id.clone(), tx);
            created.target_id
        };
        // The browser attaches the new target (paused) on its own; `adopt_target` sets the
        // page up and hands it over here.
        match tokio::time::timeout(ATTACH_TIMEOUT, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(Error::target_closed(
                "page",
                Some(&target_id),
                "The new page closed before it was ready.",
            )),
            Err(_) => {
                self.inner.claims.lock().unwrap().remove(&target_id);
                let _ = browser_session
                    .send(&target::CloseTargetParams { target_id })
                    .await;
                Err(Error::other(format!(
                    "The new page was not attached within {}s.",
                    ATTACH_TIMEOUT.as_secs()
                )))
            }
        }
    }

    /// Sets up a page target the browser just attached (paused): one `new_page` created, or
    /// one a page opened itself (a popup), and lets it run.
    pub(crate) async fn adopt_target(
        &self,
        session_id: String,
        info: target::TargetInfo,
        paused: bool,
    ) {
        let claim = {
            let _gate = self.inner.creating.lock().await;
            self.inner.claims.lock().unwrap().remove(&info.target_id)
        };
        let registry = self.inner.browser.registry().clone();
        let session = registry.create_session(&session_id);
        let opener = info
            .opener_id
            .as_deref()
            .and_then(|id| self.page_by_target(id));
        let setup = async {
            Page::initialize(
                self.clone(),
                session.clone(),
                info.target_id.clone(),
                opener.as_ref(),
                &info.url,
                paused,
            )
            .await
        };
        let page = match setup.await {
            Ok(page) => page,
            Err(e) => {
                let _ = session
                    .send(&runtime::RunIfWaitingForDebuggerParams {})
                    .await;
                registry.remove_session(&session_id);
                match claim {
                    Some(tx) => {
                        let _ = self
                            .inner
                            .browser
                            .browser_session()
                            .send(&target::CloseTargetParams {
                                target_id: info.target_id.clone(),
                            })
                            .await;
                        let _ = tx.send(Err(e));
                    }
                    None if !e.is_browser_lost() => {
                        tracing::warn!(target = %info.target_id, error = %e, "a new page could not be set up");
                    }
                    None => {}
                }
                return;
            }
        };
        self.inner.browser.register_page(&session_id, &page.inner);
        self.inner
            .pages
            .lock()
            .unwrap()
            .push(Arc::downgrade(&page.inner));
        for hook in &self.inner.hooks {
            if let Err(e) = hook.on_page_created(&page).await {
                tracing::warn!(error = %e, "lifecycle hook on_page_created failed");
            }
        }
        if let Some(recorder) = self.recorder() {
            recorder.page_opened(&page);
        }
        if let Some(options) = &self.inner.options.coverage {
            page.start_automatic_coverage(options.clone()).await;
        }
        if let Some(dir) = &self.inner.options.record_video {
            let path = dir.join(format!("{}.avi", page.target_id()));
            if let Err(e) = page.start_video(&path).await {
                tracing::warn!(error = %e, path = %path.display(), "could not start recording a page");
            }
        }
        let handlers = self.inner.page_handlers.lock().unwrap().clone();
        for handler in handlers {
            handler(&page);
        }
        let _ = self.inner.page_events.send(page.clone());
        if let Some(opener) = &opener {
            opener.inner.notify_popup(&page);
        }
        if let Some(tx) = claim {
            let _ = tx.send(Ok(page));
        }
    }

    /// Takes up a tab already open in an adopted context, and holds it.
    pub(crate) async fn adopt_open_tab(&self, target_id: &str) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .claims
            .lock()
            .unwrap()
            .insert(target_id.to_owned(), tx);
        // Attaching makes the browser announce the tab, and this context, registered now,
        // takes it up as it does any page that attaches, answering the claim.
        let attached = self
            .inner
            .browser
            .browser_session()
            .send(&target::AttachToTargetParams {
                target_id: target_id.to_owned(),
                flatten: Some(true),
            })
            .await;
        if let Err(e) = attached {
            self.inner.claims.lock().unwrap().remove(target_id);
            return Err(e);
        }
        let page = tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| Error::other(format!("Tab {target_id} did not attach in time.")))?
            .map_err(|_| Error::other(format!("Tab {target_id} went away while attaching.")))??;
        self.inner.held.lock().unwrap().push(page);
        Ok(())
    }

    fn page_by_target(&self, target_id: &str) -> Option<Page> {
        self.pages()
            .into_iter()
            .find(|p| p.target_id() == target_id)
    }

    /// Calls `handler` for every page opened in this context, by `new_page` or by a page
    /// (popups and `target=_blank` links).
    pub fn on_page(&self, handler: impl Fn(&Page) + Send + Sync + 'static) {
        self.inner
            .page_handlers
            .lock()
            .unwrap()
            .push(Arc::new(handler));
    }

    /// Waits for the next page opened in this context. Starts listening as soon as it is
    /// called, so create it before the action that opens the page.
    pub fn wait_for_page(
        &self,
        timeout: Option<Duration>,
    ) -> impl std::future::Future<Output = Result<Page>> + Send + 'static {
        let mut events = self.inner.page_events.subscribe();
        let timeout = timeout.unwrap_or(self.inner.options.navigation_timeout);
        async move {
            let wait = async {
                loop {
                    match events.recv().await {
                        Ok(page) => return Ok(page),
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => {
                            return Err(Error::target_closed(
                                "context",
                                None,
                                "The context closed.",
                            ));
                        }
                    }
                }
            };
            tokio::time::timeout(timeout, wait)
                .await
                .unwrap_or_else(|_| {
                    Err(ErrorKind::WaitTimeout {
                        condition: "new page".into(),
                        timeout,
                        last_evaluated_value: None,
                        message: format!("No new page opened within {}ms.", timeout.as_millis()),
                    }
                    .into())
                })
        }
    }

    /// The pages still open in this context.
    pub fn pages(&self) -> Vec<Page> {
        let mut pages = self.inner.pages.lock().unwrap();
        pages.retain(|p| p.upgrade().is_some_and(|p| !p.is_closed()));
        pages
            .iter()
            .filter_map(|p| p.upgrade())
            .map(Page::from_inner)
            .collect()
    }

    /// Adds a script that runs in every page of this context before the page's own scripts,
    /// including pages already open (from their next navigation).
    pub async fn add_init_script(&self, script: impl Into<String>) -> Result<()> {
        let script = script.into();
        self.inner.init_scripts.lock().unwrap().push(script.clone());
        for page in self.pages() {
            page.add_init_script(script.clone()).await?;
        }
        Ok(())
    }

    /// Makes `window[name]` call `function` in every page of this context, current and
    /// future. See [`Page::expose_function`]. Fails if `name` is already exposed on the
    /// context or on one of its pages.
    pub async fn expose_function<F, Fut>(&self, name: &str, function: F) -> Result<()>
    where
        F: Fn(Vec<serde_json::Value>) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value>> + Send + 'static,
    {
        let pages = self.pages();
        if pages.iter().any(|p| p.inner.bindings.contains(name)) {
            return Err(crate::bindings::already_exposed(name));
        }
        self.inner
            .bindings
            .add(name, crate::bindings::boxed(function))?;
        for page in pages {
            page.install_binding(name).await?;
        }
        Ok(())
    }

    /// The selector strategies this context resolves selectors with: the built-in ones and
    /// those plugins registered.
    pub fn selectors(&self) -> SelectorRegistry {
        self.inner.selectors.clone()
    }

    /// Intercepts matching requests from every page in this context, current and future.
    /// Page routes take precedence. See [`Page::route`].
    pub async fn route<F, Fut>(
        &self,
        pattern: impl Into<crate::network::RoutePattern>,
        handler: F,
    ) -> Result<crate::network::RouteId>
    where
        F: Fn(std::sync::Arc<crate::network::Route>) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let entry = crate::network::make_route_entry(pattern.into(), handler);
        let id = crate::network::RouteId(entry.id);
        self.inner.routes.lock().unwrap().push(entry);
        for page in self.pages() {
            page.sync_fetch().await?;
        }
        Ok(id)
    }

    /// Removes a route added with [`BrowserContext::route`].
    pub async fn unroute(&self, id: crate::network::RouteId) -> Result<()> {
        self.inner.routes.lock().unwrap().retain(|r| r.id != id.0);
        for page in self.pages() {
            page.sync_fetch().await?;
        }
        Ok(())
    }

    /// Every cookie in this context.
    pub async fn cookies(&self) -> Result<Vec<Cookie>> {
        let result = self
            .inner
            .browser
            .browser_session()
            .send(&storage::GetCookiesParams {
                browser_context_id: Some(self.inner.id.clone()),
            })
            .await?;
        Ok(result
            .cookies
            .into_iter()
            .map(|c| Cookie {
                name: c.name,
                value: c.value,
                domain: Some(c.domain),
                path: Some(c.path),
                expires: (!c.session).then_some(c.expires),
                http_only: c.http_only,
                secure: c.secure,
                url: None,
            })
            .collect())
    }

    /// Adds cookies. Each needs either a `url` or a `domain` and `path`.
    pub async fn add_cookies(&self, cookies: &[Cookie]) -> Result<()> {
        let params = cookies
            .iter()
            .map(|c| network::CookieParam {
                name: c.name.clone(),
                value: c.value.clone(),
                url: c.url.clone(),
                domain: c.domain.clone(),
                path: c.path.clone(),
                secure: Some(c.secure),
                http_only: Some(c.http_only),
                expires: c.expires,
                ..Default::default()
            })
            .collect();
        self.inner
            .browser
            .browser_session()
            .send(&storage::SetCookiesParams {
                cookies: params,
                browser_context_id: Some(self.inner.id.clone()),
            })
            .await?;
        Ok(())
    }

    /// Removes every cookie in this context.
    pub async fn clear_cookies(&self) -> Result<()> {
        self.inner
            .browser
            .browser_session()
            .send(&storage::ClearCookiesParams {
                browser_context_id: Some(self.inner.id.clone()),
            })
            .await?;
        Ok(())
    }

    /// The context's cookies, and the local storage of the origin each of its pages is on. Save
    /// it with [`StorageState::save`](crate::storage::StorageState::save) to start other
    /// contexts from it.
    ///
    /// A cross-site iframe's storage is left out: Chrome partitions it by the site that embeds
    /// it, so it is not the storage that origin has when visited directly, and cannot be set
    /// again the way a page's own storage can. A same-origin iframe shares its page's storage.
    pub async fn storage_state(&self) -> Result<crate::storage::StorageState> {
        use crate::storage::{OriginStorage, StorageItem, StorageState, StoredCookie};
        let result = self
            .inner
            .browser
            .browser_session()
            .send(&storage::GetCookiesParams {
                browser_context_id: Some(self.inner.id.clone()),
            })
            .await?;
        let cookies = result
            .cookies
            .into_iter()
            .map(|c| StoredCookie {
                expires: if c.session { -1.0 } else { c.expires },
                same_site: c.same_site.and_then(same_site_from_cdp),
                name: c.name,
                value: c.value,
                domain: c.domain,
                path: c.path,
                http_only: c.http_only,
                secure: c.secure,
            })
            .collect();

        let mut origins: Vec<OriginStorage> = Vec::new();
        for page in self.pages() {
            // A page on an opaque origin (about:blank, data:) has no storage to keep, and one
            // whose storage the browser refuses to open is skipped.
            let Ok(Some((origin, entries))) = page
                .evaluate::<Option<(String, Vec<(String, String)>)>>(READ_LOCAL_STORAGE)
                .await
            else {
                continue;
            };
            if entries.is_empty() || origins.iter().any(|o| o.origin == origin) {
                continue;
            }
            origins.push(OriginStorage {
                origin,
                local_storage: entries
                    .into_iter()
                    .map(|(name, value)| StorageItem { name, value })
                    .collect(),
            });
        }
        Ok(StorageState { cookies, origins })
    }

    /// Adds the cookies and local storage in `state` to this context.
    ///
    /// Local storage can only be written by a page on its origin, so this opens one temporary
    /// page, takes it to each origin with a route that answers with an empty document (nothing
    /// goes to the network), writes the entries and closes it. Lifecycle hooks see that page.
    pub async fn set_storage_state(&self, state: &crate::storage::StorageState) -> Result<()> {
        if !state.cookies.is_empty() {
            let cookies = state
                .cookies
                .iter()
                .map(|c| network::CookieParam {
                    name: c.name.clone(),
                    value: c.value.clone(),
                    domain: Some(c.domain.clone()),
                    path: Some(c.path.clone()),
                    secure: Some(c.secure),
                    http_only: Some(c.http_only),
                    same_site: c.same_site.map(same_site_to_cdp),
                    expires: (c.expires >= 0.0).then_some(c.expires),
                    ..Default::default()
                })
                .collect();
            self.inner
                .browser
                .browser_session()
                .send(&storage::SetCookiesParams {
                    cookies,
                    browser_context_id: Some(self.inner.id.clone()),
                })
                .await?;
        }

        let origins: Vec<_> = state
            .origins
            .iter()
            .filter(|o| !o.local_storage.is_empty())
            .collect();
        if origins.is_empty() {
            return Ok(());
        }
        let page = self.new_page().await?;
        let written = async {
            page.route("**", |route| async move {
                let _ = route
                    .fulfill(crate::network::FulfillOptions::html(""))
                    .await;
            })
            .await?;
            for origin in origins {
                page.goto(&format!("{}/", origin.origin.trim_end_matches('/')))
                    .await?;
                let entries: Vec<(&str, &str)> = origin
                    .local_storage
                    .iter()
                    .map(|i| (i.name.as_str(), i.value.as_str()))
                    .collect();
                page.evaluate_with::<(), _>(WRITE_LOCAL_STORAGE, &entries)
                    .await?;
            }
            Ok::<(), Error>(())
        }
        .await;
        let _ = page.close().await;
        written
    }

    /// Grants `permissions` to `origin` (such as `https://maps.test`), or to every origin when
    /// `origin` is `None`, adding to what was granted before. The rest stay as the browser
    /// has them: a headless browser denies a permission it would otherwise prompt for.
    ///
    /// Names are those of the Permissions API (`navigator.permissions.query`): `geolocation`,
    /// `notifications`, `camera`, `microphone`, `clipboard-read`, `clipboard-write`, `midi`,
    /// `midi-sysex`, `background-sync`, `periodic-background-sync`, `payment-handler`,
    /// `storage-access`, `persistent-storage`, `local-fonts`, `idle-detection`,
    /// `screen-wake-lock`, `system-wake-lock`, `window-management`, `keyboard-lock`,
    /// `pointer-lock`, `local-network-access`, `nfc`, `display-capture`, `speaker-selection`,
    /// and the sensors `accelerometer`, `gyroscope`, `magnetometer` and
    /// `ambient-light-sensor`. Chrome's own names for its permission types (`videoCapture`,
    /// `sensors`, ...) are accepted too.
    ///
    /// ```no_run
    /// # async fn example(context: agito::BrowserContext) -> agito::Result<()> {
    /// use agito::Geolocation;
    ///
    /// context.grant_permissions(&["geolocation"], Some("https://maps.test")).await?;
    /// context.set_geolocation(Some(Geolocation::new(48.8584, 2.2945))).await?;
    /// # Ok(()) }
    /// ```
    pub async fn grant_permissions(
        &self,
        permissions: &[impl AsRef<str>],
        origin: Option<&str>,
    ) -> Result<()> {
        let types = crate::permissions::permission_types(permissions)?;
        let origin = origin.map(|o| o.trim_end_matches('/').to_owned());
        let all = {
            let granted = self.inner.granted.lock().unwrap();
            let mut all = granted.get(&origin).cloned().unwrap_or_default();
            for t in types {
                if !all.contains(&t) {
                    all.push(t);
                }
            }
            all
        };
        self.inner
            .browser
            .browser_session()
            .send(&cdp_browser::GrantPermissionsParams {
                permissions: all.clone(),
                origin: origin.clone(),
                browser_context_id: Some(self.inner.id.clone()),
            })
            .await?;
        self.inner.granted.lock().unwrap().insert(origin, all);
        Ok(())
    }

    /// Takes back every permission granted to this context, by
    /// [`ContextOptions::permissions`] or [`grant_permissions`](Self::grant_permissions).
    pub async fn clear_permissions(&self) -> Result<()> {
        self.inner
            .browser
            .browser_session()
            .send(&cdp_browser::ResetPermissionsParams {
                browser_context_id: Some(self.inner.id.clone()),
            })
            .await?;
        self.inner.granted.lock().unwrap().clear();
        Ok(())
    }

    /// Changes the position `navigator.geolocation` reports in every page of the context,
    /// open and future; `None` goes back to the machine's own. Pages see it only with the
    /// `geolocation` permission.
    pub async fn set_geolocation(&self, geolocation: Option<Geolocation>) -> Result<()> {
        if let Some(g) = &geolocation {
            g.validate()?;
        }
        *self.inner.geolocation.lock().unwrap() = geolocation;
        for page in self.pages() {
            match page.apply_geolocation(geolocation).await {
                Err(e) if page.is_closed() || e.is_browser_lost() => {}
                other => other?,
            }
        }
        Ok(())
    }

    /// The position pages report, if one is set.
    pub fn geolocation(&self) -> Option<Geolocation> {
        *self.inner.geolocation.lock().unwrap()
    }

    /// What this context's automatic accessibility audits have found so far, each violation
    /// once. Empty when [`ContextOptions::accessibility`] has audits off.
    pub fn accessibility_violations(&self) -> Vec<crate::accessibility::Violation> {
        self.inner.accessibility_found.lock().unwrap().clone()
    }

    /// The code coverage of this context's pages, added up, when
    /// [`ContextOptions::coverage`] is set; empty otherwise. A page's coverage is added when
    /// it closes, or when the context does, so read this after
    /// [`close`](Self::close) for every page.
    ///
    /// ```no_run
    /// # async fn example(browser: agito::Browser) -> agito::Result<()> {
    /// use agito::coverage::CoverageOptions;
    ///
    /// let context = browser
    ///     .new_context(agito::ContextOptions {
    ///         coverage: Some(CoverageOptions::default()),
    ///         ..Default::default()
    ///     })
    ///     .await?;
    /// let page = context.new_page().await?;
    /// page.goto("https://shop.test/").await?;
    /// context.close().await?;
    /// println!("JS lines {}", context.coverage().summary().js_lines);
    /// # Ok(()) }
    /// ```
    pub fn coverage(&self) -> crate::coverage::Coverage {
        self.inner.coverage.lock().unwrap().clone()
    }

    /// Adds a page's coverage to the context's total.
    pub(crate) fn add_coverage(&self, coverage: crate::coverage::Coverage) {
        self.inner.coverage.lock().unwrap().merge(coverage);
    }

    /// Closes every page in the context and the context itself.
    pub async fn close(&self) -> Result<()> {
        if self.inner.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        // Coverage is read while the pages are still there to ask.
        futures::future::join_all(self.pages().iter().map(Page::collect_automatic_coverage)).await;
        // Videos are finished while their pages still paint, so the files are whole when
        // close returns.
        futures::future::join_all(self.pages().iter().map(Page::finish_video)).await;
        for page in self.pages() {
            page.inner.mark_closed();
        }
        self.inner.held.lock().unwrap().clear();
        // A trace never stopped would hold the context's pages, and so the context, forever.
        self.inner.tracer.lock().unwrap().take();
        // The browser's own context is somebody's working state: let go of it, and leave its
        // windows open.
        let result = if self.inner.adopted || self.inner.browser.inner.connection.is_closed() {
            Ok(())
        } else {
            self.inner
                .browser
                .browser_session()
                .send(&target::DisposeBrowserContextParams {
                    browser_context_id: self.inner.id.clone(),
                })
                .await
                .map(|_| ())
        };
        self.inner.plugin_host.unload().await;
        let _ = std::fs::remove_dir_all(&self.inner.download_dir);
        result
    }

    /// Whether the context has been closed.
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }
}

impl std::fmt::Debug for BrowserContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserContext")
            .field("id", &self.inner.id)
            .finish()
    }
}
