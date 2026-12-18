//! Who gets which decks. Without `DJ_PASSWORD` there is one set of decks and no login.
//! With it, every signed-in browser gets its own decks, mixer and AI DJ, while the
//! library, stems and jobs are shared.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{header, HeaderMap};
use dj_core::{output, Engine};
use parking_lot::Mutex;
use ring::{hmac, rand};
use tokio::task::JoinHandle;

use crate::agent;
use crate::app::App;

const COOKIE: &str = "dj_session";
const COOKIE_DAYS: u64 = 30;
/// Decoded songs take hundreds of megabytes, so abandoned decks are closed.
const IDLE: Duration = Duration::from_secs(15 * 60);
pub const SAMPLE_RATE: u32 = 48_000;

struct Session {
    app: Arc<App>,
    last_used: Instant,
    tasks: [JoinHandle<()>; 2],
}

pub struct Sessions {
    pub(crate) root: Arc<App>,
    password: Option<String>,
    open: Mutex<HashMap<String, Session>>,
}

fn run(app: &Arc<App>) -> [JoinHandle<()>; 2] {
    [tokio::spawn(app.clone().run_ticker()), tokio::spawn(agent::run(app.clone()))]
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    (text.len() % 2 == 0).then(|| text.as_bytes().chunks(2).map(byte).collect())?
}

fn key(password: &str) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, password.as_bytes())
}

impl Sessions {
    /// Everyone shares `app`, which the caller runs.
    pub fn shared(app: Arc<App>) -> Arc<Self> {
        Arc::new(Self { root: app, password: None, open: Mutex::default() })
    }

    /// The public station runs on root, signed-in mixers get separate decks.
    pub fn private(root: Arc<App>, password: String) -> Arc<Self> {
        Arc::new(Self { root, password: Some(password), open: Mutex::default() })
    }

    /// A cookie for a new session, or `None` if the password is wrong.
    pub fn login(&self, password: &str, secure: bool) -> Option<String> {
        let key = key(self.password.as_deref()?);
        // Comparing MACs takes the same time wherever the passwords differ.
        hmac::verify(&key, b"login", hmac::sign(&self::key(password), b"login").as_ref()).ok()?;
        let id = hex(&rand::generate::<[u8; 16]>(&rand::SystemRandom::new()).ok()?.expose());
        let mac = hex(hmac::sign(&key, id.as_bytes()).as_ref());
        let secure = if secure { "; Secure" } else { "" };
        Some(format!(
            "{COOKIE}={id}.{mac}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax{secure}",
            COOKIE_DAYS * 24 * 3600
        ))
    }

    /// The signed session id in the request's cookie. Changing the password signs everyone out.
    fn id(&self, headers: &HeaderMap) -> Option<String> {
        let key = key(self.password.as_deref()?);
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('=')?.split_once('.'))
            .find(|(id, mac)| unhex(mac).is_some_and(|mac| hmac::verify(&key, id.as_bytes(), &mac).is_ok()))
            .map(|(id, _)| id.to_string())
    }

    pub fn signed_in(&self, headers: &HeaderMap) -> bool {
        self.password.is_none() || self.id(headers).is_some()
    }

    /// The decks this request controls, or `None` if it isn't signed in.
    pub fn app(&self, headers: &HeaderMap) -> Option<Arc<App>> {
        if self.password.is_none() {
            return Some(self.root.clone());
        }
        let id = self.id(headers)?;
        let mut open = self.open.lock();
        let session = open.entry(id).or_insert_with(|| {
            let engine = Arc::new(Mutex::new(Engine::new(SAMPLE_RATE)));
            output::start_silent(&engine);
            let app = self.root.sibling(engine);
            Session { tasks: run(&app), app, last_used: Instant::now() }
        });
        session.last_used = Instant::now();
        Some(session.app.clone())
    }

    fn close_idle(&self, idle: Duration) {
        self.open.lock().retain(|_, s| {
            if s.app.tx.receiver_count() > 0 || s.app.audio.receiver_count() > 0 {
                s.last_used = Instant::now();
            }
            let keep = s.last_used.elapsed() < idle;
            if !keep {
                // Also stops the AI DJ, so nobody pays for a set without listeners.
                s.tasks.iter().for_each(JoinHandle::abort);
            }
            keep
        });
    }

    pub async fn run(self: Arc<Self>) {
        let hosted = self.password.is_some();
        if hosted { output::start_silent(&self.root.engine); }
        let [ticker, dj] = run(&self.root);
        tokio::spawn(agent::radio::run(self.root.clone(), hosted));
        if !hosted {
            let _ = tokio::join!(ticker, dj);
            return;
        }
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            self.close_idle(IDLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{library::Library, stems};
    use dj_core::protocol::Command;

    fn sessions() -> Arc<Sessions> {
        let root = std::env::temp_dir().join(format!("dj-sessions-{}", std::process::id()));
        let library = Library::new(root.join("library"), root.join("data")).unwrap();
        let stems = stems::StemService::new(stems::StemConfig::from_env(&root, &root.join("data")));
        let app = App::new(Arc::new(Mutex::new(Engine::new(SAMPLE_RATE))), library, stems);
        Sessions::private(app, "open sesame".into())
    }

    fn sign_in(s: &Sessions) -> HeaderMap {
        let cookie = s.login("open sesame", true).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, cookie.split(';').next().unwrap().parse().unwrap());
        headers
    }

    #[tokio::test]
    async fn only_the_password_opens_a_session() {
        let s = sessions();
        assert!(s.login("wrong", true).is_none() && s.login("", true).is_none());
        assert!(s.app(&HeaderMap::new()).is_none());
        let good = sign_in(&s);
        assert!(s.app(&good).is_some());
        let value = good[header::COOKIE].to_str().unwrap();
        for forged in [value.replace("dj_session=", "dj_session=0"), value[..value.len() - 2].into(), "dj_session=a.".into()] {
            let mut headers = HeaderMap::new();
            headers.insert(header::COOKIE, forged.parse().unwrap());
            assert!(!s.signed_in(&headers), "{forged}");
        }
    }

    #[tokio::test]
    async fn sessions_have_their_own_decks_and_close_when_idle() {
        let s = sessions();
        let (one, two) = (sign_in(&s), sign_in(&s));
        let (a, b) = (s.app(&one).unwrap(), s.app(&two).unwrap());
        assert!(Arc::ptr_eq(&a, &s.app(&one).unwrap()) && Arc::ptr_eq(&a.library, &b.library));
        let set = r#"{"type":"set_param","param":{"kind":"crossfader"},"value":1}"#;
        let state = |app: &App| serde_json::to_value(app.engine.lock().peek()).unwrap();
        let before = state(&b)["crossfader"].clone();
        assert!(a.execute(serde_json::from_str::<Command>(set).unwrap()).ok);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(before.is_number() && state(&b)["crossfader"] == before);
        assert_ne!(state(&a)["crossfader"], before);

        let engine = Arc::downgrade(&a.engine);
        let listener = b.tx.subscribe();
        drop((a, b));
        s.close_idle(Duration::ZERO);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(engine.upgrade().is_none(), "an idle session must free its audio");
        assert_eq!(s.open.lock().len(), 0);
        drop(listener);
    }
}
