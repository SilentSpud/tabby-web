//! `/api/1/configs`: the caller's own configs only, with DRF's request parsing and error shapes.
use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use bytes::Bytes;
use http::{HeaderMap, StatusCode, header};
use serde::Serialize;
use serde_json::{Map, Value, json};
use tabby_core::configs::{self, ConfigInput, NAME_MAX, VERSION_MAX};
use tabby_core::entities::config;
use tabby_core::util::drf_datetime;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{ApiError, ApiResult};

#[derive(Serialize)]
pub struct ConfigOut {
    id: i64,
    name: String,
    content: String,
    last_used_with_version: Option<String>,
    created_at: String,
    modified_at: String,
    user: i64,
}

impl From<config::Model> for ConfigOut {
    fn from(c: config::Model) -> Self {
        ConfigOut {
            id: c.id,
            name: c.name,
            content: c.content,
            last_used_with_version: c.last_used_with_version,
            created_at: drf_datetime(&c.created_at),
            modified_at: drf_datetime(&c.modified_at),
            user: c.user_id,
        }
    }
}

fn python_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// A request body as DRF's JSON and form parsers read it. An empty body is an empty object.
pub(crate) fn parse_body(headers: &HeaderMap, body: &Bytes) -> ApiResult<Map<String, Value>> {
    if body.is_empty() {
        return Ok(Map::new());
    }
    let content_type = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let media = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let value = match media.as_str() {
        // The desktop app has always sent JSON; a missing type is read as JSON rather than refused
        "application/json" | "" => serde_json::from_slice::<Value>(body)
            .map_err(|e| ApiError::bad_request(format!("JSON parse error - {e}")))?,
        "application/x-www-form-urlencoded" => Value::Object(
            url::form_urlencoded::parse(body).map(|(k, v)| (k.into_owned(), Value::String(v.into_owned()))).collect(),
        ),
        _ => {
            return Err(ApiError::Detail(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                format!("Unsupported media type \"{content_type}\" in request."),
            ));
        }
    };
    match value {
        Value::Object(map) => Ok(map),
        Value::Null => {
            Err(ApiError::Fields(BTreeMap::from([("non_field_errors".into(), vec!["No data provided".into()])])))
        }
        other => Err(ApiError::Fields(BTreeMap::from([(
            "non_field_errors".into(),
            vec![format!("Invalid data. Expected a dictionary, but got {}.", python_type(&other))],
        )]))),
    }
}

/// DRF field validation over a parsed body, collecting every error before failing.
pub(crate) struct Fields<'a> {
    data: &'a Map<String, Value>,
    errors: BTreeMap<String, Vec<String>>,
}

impl<'a> Fields<'a> {
    pub(crate) fn new(data: &'a Map<String, Value>) -> Self {
        Fields { data, errors: BTreeMap::new() }
    }

    fn fail(&mut self, name: &str, message: impl Into<String>) {
        self.errors.entry(name.to_owned()).or_default().push(message.into());
    }

    /// `CharField`: trims, turns numbers into strings, `None` when absent, `Some(None)` for an allowed null.
    pub(crate) fn char(
        &mut self,
        name: &str,
        max: usize,
        allow_null: bool,
        allow_blank: bool,
    ) -> Option<Option<String>> {
        let value = self.data.get(name)?;
        let text = match value {
            Value::Null if allow_null => return Some(None),
            Value::Null => {
                self.fail(name, "This field may not be null.");
                return None;
            }
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            _ => {
                self.fail(name, "Not a valid string.");
                return None;
            }
        };
        if text.is_empty() && !allow_blank {
            self.fail(name, "This field may not be blank.");
            return None;
        }
        if text.chars().count() > max {
            self.fail(name, format!("Ensure this field has no more than {max} characters."));
            return None;
        }
        Some(Some(text))
    }

    /// `PrimaryKeyRelatedField(allow_null=True)`; whether the row exists is the service's check.
    pub(crate) fn pk(&mut self, name: &str) -> Option<Option<i64>> {
        let value = self.data.get(name)?;
        match value {
            Value::Null => Some(None),
            Value::String(s) if s.is_empty() => Some(None),
            Value::Number(n) if n.as_i64().is_some() => Some(n.as_i64()),
            Value::String(s) if s.trim().parse::<i64>().is_ok() => s.trim().parse().ok().map(Some),
            Value::String(s) => {
                self.fail(name, format!("Invalid pk \"{s}\" - object does not exist."));
                None
            }
            other => {
                let kind = python_type(other);
                self.fail(name, format!("Incorrect type. Expected pk value, received {kind}."));
                None
            }
        }
    }

    pub(crate) fn finish(self) -> ApiResult<()> {
        if self.errors.is_empty() { Ok(()) } else { Err(ApiError::Fields(self.errors)) }
    }
}

fn input(data: &Map<String, Value>) -> ApiResult<ConfigInput> {
    let mut f = Fields::new(data);
    // Absent, `name` gets the dated default; blank is refused like any CharField
    let name = f.char("name", NAME_MAX, false, false).flatten();
    let content = f.char("content", usize::MAX, false, false).flatten();
    let last_used_with_version = f.char("last_used_with_version", VERSION_MAX, true, false);
    f.finish()?;
    Ok(ConfigInput { name, content, last_used_with_version })
}

/// Django's `<pk>` lookup: anything that isn't an id is simply not found.
fn parse_id(id: &str) -> ApiResult<i64> {
    id.parse().map_err(|_| ApiError::not_found())
}

async fn list(State(state): State<AppState>, CurrentUser(user): CurrentUser) -> ApiResult<Json<Vec<ConfigOut>>> {
    Ok(Json(configs::list(&state.db, user.id).await?.into_iter().map(Into::into).collect()))
}

async fn create(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let input = input(&parse_body(&headers, &body)?)?;
    let created = configs::create(&state.db, user.id, input).await?;
    Ok((StatusCode::CREATED, Json(ConfigOut::from(created))).into_response())
}

async fn retrieve(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<ConfigOut>> {
    Ok(Json(configs::get(&state.db, user.id, parse_id(&id)?).await?.into()))
}

/// PUT and PATCH behave alike: every field has a default, so DRF required none of them on PUT either.
async fn update(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<ConfigOut>> {
    let id = parse_id(&id)?;
    // The row is looked up before the body is read, so someone else's id is a 404 whatever the body holds
    configs::get(&state.db, user.id, id).await?;
    let input = input(&parse_body(&headers, &body)?)?;
    Ok(Json(configs::update(&state.db, user.id, id, input).await?.into()))
}

async fn destroy(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    configs::delete(&state.db, user.id, parse_id(&id)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// DRF's metadata answer to OPTIONS, which also required a signed-in caller.
async fn options(CurrentUser(_): CurrentUser) -> Json<Value> {
    Json(json!({
        "name": "Config",
        "description": "",
        "renders": ["application/json", "text/html"],
        "parses": ["application/json", "application/x-www-form-urlencoded", "multipart/form-data"],
    }))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/1/configs", get(list).post(create).options(options))
        .route("/api/1/configs/{id}", get(retrieve).put(update).patch(update).delete(destroy).options(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn char_fields() {
        let data = fields(json!({"a": "  x  ", "b": 5, "c": true, "d": "", "e": null, "f": "toolong"}));
        let mut f = Fields::new(&data);
        assert_eq!(f.char("a", 10, false, false), Some(Some("x".into())));
        assert_eq!(f.char("b", 10, false, false), Some(Some("5".into())));
        assert_eq!(f.char("c", 10, false, false), None);
        assert_eq!(f.char("d", 10, true, false), None);
        assert_eq!(f.char("e", 10, true, false), Some(None));
        assert_eq!(f.char("f", 3, false, false), None);
        assert_eq!(f.char("missing", 3, false, false), None);
        let ApiError::Fields(errors) = f.finish().unwrap_err() else { panic!() };
        assert_eq!(errors["c"], vec!["Not a valid string."]);
        assert_eq!(errors["d"], vec!["This field may not be blank."]);
        assert_eq!(errors["f"], vec!["Ensure this field has no more than 3 characters."]);
        assert_eq!(errors.len(), 3);
    }

    #[test]
    fn pk_fields() {
        let data = fields(json!({"a": 3, "b": "4", "c": "", "d": null, "e": true, "f": "x"}));
        let mut f = Fields::new(&data);
        assert_eq!(f.pk("a"), Some(Some(3)));
        assert_eq!(f.pk("b"), Some(Some(4)));
        assert_eq!(f.pk("c"), Some(None));
        assert_eq!(f.pk("d"), Some(None));
        assert_eq!(f.pk("e"), None);
        assert_eq!(f.pk("f"), None);
        let ApiError::Fields(errors) = f.finish().unwrap_err() else { panic!() };
        assert_eq!(errors["e"], vec!["Incorrect type. Expected pk value, received bool."]);
    }

    #[test]
    fn bodies() {
        let mut h = HeaderMap::new();
        assert!(parse_body(&h, &Bytes::new()).unwrap().is_empty());
        assert_eq!(parse_body(&h, &Bytes::from("{\"a\":1}")).unwrap()["a"], 1);
        h.insert(header::CONTENT_TYPE, "application/x-www-form-urlencoded".parse().unwrap());
        assert_eq!(parse_body(&h, &Bytes::from("name=Form")).unwrap()["name"], "Form");
        h.insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
        assert!(matches!(
            parse_body(&h, &Bytes::from("x")),
            Err(ApiError::Detail(StatusCode::UNSUPPORTED_MEDIA_TYPE, _))
        ));
        h.insert(header::CONTENT_TYPE, "application/json; charset=utf-8".parse().unwrap());
        assert!(matches!(parse_body(&h, &Bytes::from("{")), Err(ApiError::Detail(StatusCode::BAD_REQUEST, _))));
        assert!(matches!(parse_body(&h, &Bytes::from("[1]")), Err(ApiError::Fields(_))));
    }
}
