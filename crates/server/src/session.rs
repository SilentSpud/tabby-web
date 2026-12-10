//! Database-backed sessions in `tabby_session`, saved only when changed, like Django's.
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use chrono::Duration;
use http::header;
use sea_orm::sea_query::Expr;
use sea_orm::{ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tabby_core::entities::session;
use tabby_core::util;

use crate::AppState;
use crate::cookies;

pub const COOKIE: &str = "sessionid";
/// Two weeks, Django's `SESSION_COOKIE_AGE`.
pub const AGE: i64 = 1_209_600;
/// For a session nobody has logged into: what a login start stores needs only to outlive the provider's page.
pub const PENDING_AGE: i64 = 3600;
const USER_KEY: &str = "_auth_user_id";

#[derive(Default)]
struct Inner {
    /// The key the request arrived with, if it named a live session.
    loaded: Option<String>,
    /// Set once the key must change: login (fixation) or a first save.
    cycled: bool,
    data: Map<String, Value>,
    modified: bool,
    flushed: bool,
    /// Token-authenticated requests never touch the session (Django's TokenMiddleware).
    disabled: bool,
}

/// The request's session. Cheap to clone; changes are written after the handler returns.
#[derive(Clone, Default)]
pub struct Session(Arc<Mutex<Inner>>);

impl Session {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.lock().data.get(key).and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    pub fn insert(&self, key: &str, value: impl Serialize) {
        let mut inner = self.lock();
        inner.data.insert(key.to_owned(), serde_json::to_value(value).unwrap_or(Value::Null));
        inner.modified = true;
    }

    pub fn remove(&self, key: &str) -> Option<Value> {
        let mut inner = self.lock();
        let old = inner.data.remove(key);
        inner.modified |= old.is_some();
        old
    }

    pub fn user_id(&self) -> Option<i64> {
        user_of(&self.lock().data)
    }

    /// Logs `user_id` in. A different user's data is dropped and the key always changes.
    pub fn login(&self, user_id: i64) {
        if self.user_id().is_some_and(|id| id != user_id) {
            self.lock().data.clear();
        }
        let mut inner = self.lock();
        inner.data.insert(USER_KEY.to_owned(), Value::String(user_id.to_string()));
        inner.cycled = true;
        inner.modified = true;
    }

    /// Logout: drop the data and the stored row, expire the cookie.
    pub fn flush(&self) {
        let mut inner = self.lock();
        inner.data.clear();
        inner.flushed = true;
        inner.modified = false;
        inner.cycled = false;
    }

    pub fn disable(&self) {
        self.lock().disabled = true;
    }
}

/// Django stores the id as a string.
fn user_of(data: &Map<String, Value>) -> Option<i64> {
    match data.get(USER_KEY)? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

/// Seconds a session with `data` lives: logged in, or only part way through a login.
fn age_of(data: &Map<String, Value>) -> i64 {
    if user_of(data).is_some() { AGE } else { PENDING_AGE }
}

fn new_key() -> String {
    util::random_string(32).to_ascii_lowercase()
}

async fn load<C: ConnectionTrait>(db: &C, key: &str) -> Option<Map<String, Value>> {
    let row = session::Entity::find_by_id(key.to_owned())
        .filter(session::Column::ExpiryDate.gt(util::now()))
        .one(db)
        .await
        .ok()??;
    serde_json::from_str(&row.data).ok()
}

/// Stores `data` under a new key and returns it.
pub async fn store_new<C: ConnectionTrait>(db: &C, data: &Map<String, Value>) -> Result<String, sea_orm::DbErr> {
    let key = new_key();
    session::Entity::insert(session::ActiveModel {
        id: Set(key.clone()),
        data: Set(Value::Object(data.clone()).to_string()),
        expiry_date: Set(util::now() + Duration::seconds(age_of(data))),
        user_id: Set(user_of(data)),
    })
    .exec(db)
    .await?;
    Ok(key)
}

async fn delete<C: ConnectionTrait>(db: &C, key: &str) -> Result<(), sea_orm::DbErr> {
    session::Entity::delete_by_id(key.to_owned()).exec(db).await.map(|_| ())
}

/// Ends every session `user_id` has, wherever they are. Returns how many there were.
pub async fn delete_for_user<C: ConnectionTrait>(db: &C, user_id: i64) -> Result<u64, sea_orm::DbErr> {
    tabby_core::users::end_sessions(db, user_id).await
}

pub async fn delete_expired<C: ConnectionTrait>(db: &C) -> Result<u64, sea_orm::DbErr> {
    let res = session::Entity::delete_many().filter(session::Column::ExpiryDate.lt(util::now())).exec(db).await?;
    Ok(res.rows_affected)
}

pub async fn layer(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let sent = cookies::get(req.headers(), COOKIE).filter(|k| !k.is_empty());
    let policy = cookies::for_request(state.settings.session_cookie(), req.headers());
    let session = Session::default();
    if let Some(key) = &sent
        && let Some(data) = load(&state.db, key).await
    {
        let mut inner = session.lock();
        inner.loaded = Some(key.clone());
        inner.data = data;
    }
    req.extensions_mut().insert(session.clone());

    let mut res = next.run(req).await;

    let (loaded, data, modified, flushed, cycled, disabled) = {
        let inner = session.lock();
        (inner.loaded.clone(), inner.data.clone(), inner.modified, inner.flushed, inner.cycled, inner.disabled)
    };
    if disabled {
        return res;
    }
    let expire = |res: &mut Response| {
        // Django's delete_cookie leaves HttpOnly off
        res.headers_mut().append(header::SET_COOKIE, cookies::set(COOKIE, "", 0, false, &policy));
    };
    if flushed || (modified && data.is_empty()) {
        if let Some(key) = &loaded
            && let Err(e) = delete(&state.db, key).await
        {
            tracing::error!("deleting a session failed: {e}");
        }
        if sent.is_some() {
            expire(&mut res);
        }
        return res;
    }
    if !modified || res.status().is_server_error() {
        return res;
    }
    let age = age_of(&data);
    let result = match (&loaded, cycled) {
        (Some(key), false) => session::Entity::update_many()
            .col_expr(session::Column::Data, Expr::value(Value::Object(data.clone()).to_string()))
            .col_expr(session::Column::ExpiryDate, Expr::value(util::now() + Duration::seconds(age)))
            .col_expr(session::Column::UserId, Expr::value(user_of(&data)))
            .filter(session::Column::Id.eq(key.clone()))
            .exec(&state.db)
            .await
            .map(|_| key.clone()),
        _ => {
            if let Some(old) = &loaded {
                let _ = delete(&state.db, old).await;
            }
            store_new(&state.db, &data).await
        }
    };
    match result {
        Ok(key) => {
            // The cookie keeps Django's age either way: the row's expiry is what ends a pending session
            res.headers_mut().append(header::SET_COOKIE, cookies::set(COOKIE, &key, AGE, true, &policy));
        }
        Err(e) => tracing::error!("saving a session failed: {e}"),
    }
    res
}
