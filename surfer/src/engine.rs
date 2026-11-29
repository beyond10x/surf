//! An independent Surf browser session for each open Surfer tab.

mod process;
mod readout;

use process::Transport;
use readout::{Answer, SessionState};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_ADDRESS: usize = 16_000;
const MAX_FIELD: usize = 16_000;
const MAX_MARKDOWN_PAGES: usize = 8;
const MAX_TAB_QUEUE: usize = 32;
const MAX_SENSITIVE_VALUES: usize = 128;
const LOAD_TIMEOUT: Duration = Duration::from_secs(45);
const OPEN_TIMEOUT: Duration = Duration::from_secs(12);
const BRIEF_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

pub enum Action {
    Go(String),
    Follow(String),
    Back,
    Forward,
    Reload,
    Fill { handle: String, value: String },
    FillSecret { handle: String, value: String },
    Pick { handle: String, value: String },
    Press(String),
    Close,
}

pub struct Update {
    pub tab: u64,
    pub result: Result<Option<Page>, String>,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub url: String,
    pub title: Option<String>,
    pub status: Option<u16>,
    pub failure: Option<String>,
    pub markdown: String,
    pub markdown_truncated: bool,
    pub links: Vec<Link>,
    pub controls: Vec<Control>,
    pub can_back: bool,
    pub can_forward: bool,
    pub can_reload: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub handle: String,
    pub label: String,
    pub target: String,
    pub hidden: bool,
    pub unresolved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    pub handle: String,
    pub kind: ControlKind,
    pub label: String,
    pub value: Option<String>,
    pub hidden: bool,
    pub disabled: bool,
    pub checked: bool,
    pub required: bool,
    pub readonly: bool,
    pub password_set: bool,
    pub submits: Option<SubmitTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Text,
    Password,
    Checkbox,
    Radio,
    Select,
    Textarea,
    File,
    Button,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmitTarget {
    pub form: String,
    pub method: String,
    pub action: Option<String>,
}

pub struct Engine {
    transport: Transport,
    tabs: RefCell<HashMap<u64, Worker>>,
    retiring: RefCell<Vec<JoinHandle<()>>>,
    updates: Receiver<Update>,
    publish: Arc<dyn Fn(Update) + Send + Sync>,
}

impl Engine {
    pub fn start(
        explicit: Option<&Path>,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let transport = Transport::resolve(explicit)?;
        let (send, updates) = mpsc::channel();
        let wake = std::sync::Mutex::new(wake);
        let publish = Arc::new(move |update| {
            if send.send(update).is_ok()
                && let Ok(wake) = wake.lock()
            {
                wake();
            }
        });
        Ok(Self {
            transport,
            tabs: RefCell::default(),
            retiring: RefCell::default(),
            updates,
            publish,
        })
    }

    pub fn path(&self) -> &Path {
        self.transport.path()
    }

    pub fn send(&self, tab: u64, action: Action) -> Result<(), String> {
        self.retiring
            .borrow_mut()
            .retain(|join| !join.is_finished());
        let mut tabs = self.tabs.borrow_mut();
        let closing = matches!(action, Action::Close);
        if closing && !tabs.contains_key(&tab) {
            (self.publish)(Update {
                tab,
                result: Ok(None),
            });
            return Ok(());
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = tabs.entry(tab) {
            entry.insert(Worker::start(
                tab,
                self.transport.clone(),
                self.publish.clone(),
            )?);
        }
        tabs[&tab].send.try_send(action).map_err(|err| match err {
            TrySendError::Full(_) => "This tab has too many actions waiting.".to_string(),
            TrySendError::Disconnected(_) => "The Surf tab worker stopped.".to_string(),
        })?;
        if closing {
            self.retiring
                .borrow_mut()
                .push(tabs.remove(&tab).expect("tab was queued").join);
        }
        Ok(())
    }

    pub fn try_recv(&self) -> Option<Update> {
        self.updates.try_recv().ok()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.transport.stop();
        let mut closing = std::mem::take(self.retiring.get_mut());
        for (_, worker) in self.tabs.get_mut().drain() {
            drop(worker.send);
            closing.push(worker.join);
        }
        for join in closing {
            let _ = join.join();
        }
    }
}

struct Worker {
    send: SyncSender<Action>,
    join: JoinHandle<()>,
}

impl Worker {
    fn start(
        tab: u64,
        transport: Transport,
        publish: Arc<dyn Fn(Update) + Send + Sync>,
    ) -> Result<Self, String> {
        let (send, actions) = mpsc::sync_channel(MAX_TAB_QUEUE);
        let join = thread::Builder::new()
            .name(format!("surf-tab-{tab}"))
            .spawn(move || {
                let mut state = Tab::new(transport);
                while let Ok(action) = actions.recv() {
                    if state.transport.is_stopping() {
                        break;
                    }
                    let closing = matches!(action, Action::Close);
                    let result = state.apply(action);
                    publish(Update { tab, result });
                    if closing {
                        break;
                    }
                }
            })
            .map_err(|error| format!("Cannot start a Surf tab worker ({})", error.kind()))?;
        Ok(Self { send, join })
    }
}

struct Tab {
    transport: Transport,
    session: Option<Session>,
}

struct Session {
    id: String,
    token: String,
    sensitive_values: Vec<String>,
    current: Option<Page>,
    visits: Vec<Option<String>>,
    position: usize,
    reload_address: Option<String>,
}

enum Movement {
    Unchanged,
    Explicit(String),
    FollowOrGet,
    Post,
    Back,
    Forward,
}

impl Tab {
    fn new(transport: Transport) -> Self {
        Self {
            session: None,
            transport,
        }
    }

    fn apply(&mut self, action: Action) -> Result<Option<Page>, String> {
        if matches!(action, Action::Close) {
            return self.close().map(|()| None);
        }
        if let Action::Go(address) = &action {
            validate_address(address)?;
            if self.session.is_none() {
                self.session = Some(self.open()?);
            }
        }
        let session = self
            .session
            .as_mut()
            .ok_or("Open an address to start this tab.")?;
        let result = session.apply(&self.transport, action);
        if session.id.is_empty() {
            self.session = None;
        }
        result.map(Some)
    }

    fn open(&self) -> Result<Session, String> {
        let mut response = self
            .transport
            .call(&["open"], None, None, OPEN_TIMEOUT, false)?;
        response.require_open()?;
        let token = response
            .token
            .take()
            .ok_or("Surf opened a session without a token.")?;
        Ok(Session {
            id: response.id,
            token,
            sensitive_values: Vec::new(),
            current: None,
            visits: Vec::new(),
            position: 0,
            reload_address: None,
        })
    }

    fn close(&mut self) -> Result<(), String> {
        let Some(session) = self.session.take() else {
            return Ok(());
        };
        self.transport
            .call(&["close"], Some(&session), None, CLOSE_TIMEOUT, false)?
            .require_closed()
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl Session {
    fn apply(&mut self, transport: &Transport, action: Action) -> Result<Page, String> {
        let secret_input = matches!(action, Action::FillSecret { .. });
        let (answer, movement) = match action {
            Action::Go(address) => (
                self.call(transport, &["go", "--", &address], None)?,
                Movement::Explicit(address),
            ),
            Action::Follow(handle) => {
                validate_handle(&handle, b'l')?;
                (
                    self.call(transport, &["follow", &handle], None)?,
                    Movement::FollowOrGet,
                )
            }
            Action::Back => (self.call(transport, &["back"], None)?, Movement::Back),
            Action::Forward => (self.call(transport, &["forward"], None)?, Movement::Forward),
            Action::Reload => {
                let address = self
                    .reload_address
                    .clone()
                    .ok_or("Surf cannot reload this page safely.")?;
                (
                    self.call(transport, &["go", "--", &address], None)?,
                    Movement::Explicit(address),
                )
            }
            Action::Fill { handle, value } | Action::FillSecret { handle, value } => {
                validate_handle(&handle, b'f')?;
                validate_field(&value)?;
                // Inspect the live handle, not the caller's classification of the input.
                if secret_input
                    || self.current.as_ref().is_some_and(|page| {
                        page.controls.iter().any(|control| {
                            control.handle == handle && control.kind == ControlKind::Password
                        })
                    })
                {
                    self.remember_secret(&value)?;
                }
                (
                    self.call(transport, &["fill", &handle, "-"], Some(value.as_bytes()))?,
                    Movement::Unchanged,
                )
            }
            Action::Pick { handle, value } => {
                validate_handle(&handle, b'f')?;
                validate_field(&value)?;
                (
                    self.call(transport, &["pick", &handle, "--", &value], None)?,
                    Movement::Unchanged,
                )
            }
            Action::Press(handle) => {
                validate_handle(&handle, b'b')?;
                let can_get = self.current.as_ref().is_some_and(|page| {
                    page.controls.iter().any(|control| {
                        control.handle == handle
                            && control
                                .submits
                                .as_ref()
                                .is_some_and(|submit| submit.method == "get")
                    })
                });
                (
                    self.call(transport, &["press", &handle], None)?,
                    if can_get {
                        Movement::FollowOrGet
                    } else {
                        Movement::Post
                    },
                )
            }
            Action::Close => unreachable!("Tab handles close"),
        };
        let Some(mut page) = answer.page else {
            return Err("Surf returned no page for this action.".to_string());
        };
        self.update_history(movement, &page);
        page.can_back = self.position > 0;
        page.can_forward = self.position + 1 < self.visits.len();
        page.can_reload = self.reload_address.is_some();
        self.current = Some(page.clone());
        if page.status.is_some() {
            self.read_markdown(transport, &mut page);
        }
        self.redact_page(&mut page);
        Ok(page)
    }

    fn call(
        &mut self,
        transport: &Transport,
        words: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Answer, String> {
        let answer = transport.call(words, Some(self), input, LOAD_TIMEOUT, true)?;
        if answer.state != SessionState::Open {
            self.id.clear();
        }
        answer.require_open()?;
        Ok(answer)
    }

    fn update_history(&mut self, movement: Movement, page: &Page) {
        let loaded = page.failure.is_none();
        self.reload_address = match &movement {
            // Starting again from the user's original address preserves Surf's redirect checks.
            Movement::Explicit(address) => Some(address.clone()),
            // A literal loopback host cannot resolve to a different network later.
            Movement::FollowOrGet if loaded && is_loopback_address(&page.url) => {
                Some(page.url.clone())
            }
            Movement::Unchanged => self.reload_address.take(),
            _ => None,
        };
        if !loaded {
            return;
        }
        match movement {
            Movement::Unchanged => {}
            Movement::Explicit(_) | Movement::FollowOrGet | Movement::Post => {
                self.visits.truncate(self.position + 1);
                self.visits.push(self.reload_address.clone());
                self.position = self.visits.len() - 1;
            }
            Movement::Back | Movement::Forward => {
                self.position = if matches!(movement, Movement::Back) {
                    self.position.saturating_sub(1)
                } else {
                    (self.position + 1).min(self.visits.len().saturating_sub(1))
                };
                self.reload_address = self.visits.get(self.position).cloned().flatten();
            }
        }
    }

    fn read_markdown(&mut self, transport: &Transport, page: &mut Page) {
        let mut next = 1;
        for _ in 0..MAX_MARKDOWN_PAGES {
            let from = next.to_string();
            let text = transport
                .call(
                    &["look", "--as", "markdown", "--from-line", &from],
                    Some(self),
                    None,
                    BRIEF_TIMEOUT,
                    true,
                )
                .and_then(|answer| {
                    answer.require_open()?;
                    Ok(answer.text)
                });
            match text {
                Ok(None) if next == 1 => return,
                Ok(Some(text)) if text.first == next => {
                    for line in text.lines {
                        page.markdown.push_str(&line);
                        page.markdown.push('\n');
                        next += 1;
                    }
                    if next > text.total {
                        return;
                    }
                }
                _ => break,
            }
        }
        page.markdown_truncated = true;
    }

    fn remember_secret(&mut self, text: &str) -> Result<(), String> {
        let text = text.replace(['\n', '\r'], "");
        if !text.is_empty() && !self.sensitive_values.contains(&text) {
            if self.sensitive_values.len() == MAX_SENSITIVE_VALUES {
                return Err("Open a new tab before setting another password.".to_string());
            }
            self.sensitive_values.push(text);
        }
        Ok(())
    }

    fn redact_page(&self, page: &mut Page) {
        let clean = |value: &mut String| {
            for secret in std::iter::once(&self.token).chain(&self.sensitive_values) {
                if value.contains(secret) {
                    *value = value.replace(secret, "[redacted]");
                }
            }
        };
        strip_url_credentials(&mut page.url);
        clean(&mut page.url);
        clean(&mut page.markdown);
        for value in page.title.iter_mut().chain(page.failure.iter_mut()) {
            clean(value);
        }
        for link in &mut page.links {
            clean(&mut link.label);
            clean(&mut link.target);
        }
        for control in &mut page.controls {
            clean(&mut control.label);
            if let Some(value) = &mut control.value {
                clean(value);
            }
            if let Some(action) = control
                .submits
                .as_mut()
                .and_then(|submit| submit.action.as_mut())
            {
                clean(action);
            }
        }
    }
}

fn validate_address(address: &str) -> Result<(), String> {
    if address.len() > MAX_ADDRESS || address.chars().any(char::is_control) {
        return Err(
            "Surf needs an address without control characters, up to 16,000 bytes.".to_string(),
        );
    }
    let Some((scheme, rest)) = address.split_once("://") else {
        return Err("Enter an HTTP or HTTPS address.".to_string());
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err("Surf opens HTTP and HTTPS addresses.".to_string());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err("Enter an address with a host and without credentials.".to_string());
    }
    Ok(())
}

fn is_loopback_address(address: &str) -> bool {
    if validate_address(address).is_err() {
        return false;
    }
    let Some((_, address)) = address.split_once("://") else {
        return false;
    };
    let authority = address.split(['/', '?', '#']).next().unwrap_or_default();
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split_once(']').map(|(host, _)| host)
    } else {
        authority.split(':').next()
    };
    host.and_then(|host| host.parse::<std::net::IpAddr>().ok())
        .is_some_and(|ip| ip.is_loopback())
}

fn strip_url_credentials(address: &mut String) {
    if let Some((scheme, rest)) = address.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if let Some(last_at) = authority.rfind('@') {
            let authority_start = scheme.len() + "://".len();
            address.replace_range(authority_start..authority_start + last_at + 1, "");
        }
    }
}

fn validate_handle(handle: &str, kind: u8) -> Result<(), String> {
    match handle.as_bytes() {
        [prefix, b'1'..=b'9', rest @ ..]
            if *prefix == kind && rest.iter().all(u8::is_ascii_digit) =>
        {
            Ok(())
        }
        _ => Err("The page did not provide that Surf handle.".to_string()),
    }
}

fn validate_field(value: &str) -> Result<(), String> {
    if value.len() > MAX_FIELD {
        return Err("Surf form entries are limited to 16,000 bytes.".to_string());
    }
    Ok(())
}
