//! GitHub Sponsors check (plan §3.5, B7, B8, B15).
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use moka::future::Cache;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder};
use serde_json::{Value, json};

use crate::entities::{social_auth, user};
use crate::{CoreError, CoreResult, roles};

pub const GITHUB_GRAPHQL: &str = "https://api.github.com/graphql";
const CACHE_TTL: Duration = Duration::from_secs(30);
const PAGE_SIZE: u32 = 100;
// GitHub caps an account's sponsorships far below this; stops a misbehaving endpoint from looping forever
const MAX_PAGES: usize = 50;

const QUERY: &str = "query($first: Int!, $after: String) { viewer { sponsorshipsAsSponsor(first: $first, after: $after) { \
    pageInfo { hasNextPage endCursor } \
    nodes { sponsorable { ... on Organization { login } ... on User { login } } \
    tier { monthlyPriceInDollars isOneTimePayment } } } } }";

/// One recurring sponsorship: who is sponsored and that sponsorship's own monthly price (B7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sponsorship {
    /// Lowercase, as `GITHUB_ELIGIBLE_SPONSORSHIPS` is compared.
    pub login: String,
    pub monthly_usd: u32,
}

/// What `/api/1/user` reports. `is_pro` means an unlimited connection limit (plan §3.9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SponsorStatus {
    pub is_pro: bool,
    pub is_sponsor: bool,
    pub github_username: Option<String>,
    /// Names of the user's effective roles, default first.
    pub roles: Vec<String>,
    /// `None` is unlimited.
    pub connection_limit: Option<u32>,
}

/// A linked GitHub account, oldest first.
#[derive(Clone, Debug)]
pub struct GithubLink {
    pub login: Option<String>,
    pub access_token: Option<String>,
}

/// GraphQL client plus the per-user cache. Both outcomes are cached, unlike Django (B8).
pub struct Sponsors {
    http: reqwest::Client,
    endpoint: String,
    cache: Cache<i64, Arc<Vec<Sponsorship>>>,
}

static SHARED: LazyLock<Sponsors> = LazyLock::new(|| Sponsors::new(GITHUB_GRAPHQL));

impl Sponsors {
    pub fn new(endpoint: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("tabby-web/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(10))
            .build()
            .expect("static reqwest configuration");
        Sponsors {
            http,
            endpoint: endpoint.to_owned(),
            cache: Cache::builder().time_to_live(CACHE_TTL).max_capacity(100_000).build(),
        }
    }

    /// The process-wide instance against GitHub.
    pub fn shared() -> &'static Sponsors {
        &SHARED
    }

    /// Every sponsorship across all of the user's GitHub links (B15), cached for 30 s.
    pub async fn sponsorships(&self, db: &DatabaseConnection, user_id: i64) -> CoreResult<Arc<Vec<Sponsorship>>> {
        self.cache
            .try_get_with(user_id, async {
                let mut all = Vec::new();
                for link in github_links(db, user_id).await? {
                    let Some(token) = link.access_token.filter(|t| !t.is_empty()) else { continue };
                    match self.fetch(&token).await {
                        Ok(found) => all.extend(found),
                        // A revoked token or a GitHub outage counts as no sponsorship rather than a 500
                        Err(e) => tracing::warn!(user_id, "GitHub sponsors query failed: {e:#}"),
                    }
                }
                Ok::<_, CoreError>(Arc::new(all))
            })
            .await
            .map_err(|e| match Arc::try_unwrap(e) {
                Ok(e) => e,
                Err(e) => CoreError::Other(anyhow::anyhow!("{e}")),
            })
    }

    pub async fn invalidate(&self, user_id: i64) {
        self.cache.invalidate(&user_id).await;
    }

    async fn fetch(&self, token: &str) -> anyhow::Result<Vec<Sponsorship>> {
        let mut out = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let body: Value = self
                .http
                .post(&self.endpoint)
                .bearer_auth(token)
                .json(&json!({ "query": QUERY, "variables": { "after": after, "first": PAGE_SIZE } }))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            if let Some(errors) = body.get("errors") {
                anyhow::bail!("GraphQL errors: {errors}");
            }
            let page = &body["data"]["viewer"]["sponsorshipsAsSponsor"];
            let nodes = page["nodes"].as_array().ok_or_else(|| anyhow::anyhow!("unexpected response shape"))?;
            for node in nodes {
                let Some(login) = node["sponsorable"]["login"].as_str() else { continue };
                // One-time payments aren't recurring, matching the old totalRecurringMonthlyPriceInDollars
                if node["tier"]["isOneTimePayment"].as_bool() == Some(true) {
                    continue;
                }
                let monthly_usd = node["tier"]["monthlyPriceInDollars"].as_u64().unwrap_or(0);
                out.push(Sponsorship {
                    login: login.to_ascii_lowercase(),
                    monthly_usd: u32::try_from(monthly_usd).unwrap_or(u32::MAX),
                });
            }
            if page["pageInfo"]["hasNextPage"].as_bool() != Some(true) {
                return Ok(out);
            }
            after = page["pageInfo"]["endCursor"].as_str().map(str::to_owned);
            if after.is_none() {
                return Ok(out);
            }
        }
        Ok(out)
    }
}

/// True when one sponsorship of an eligible account pays at least `min_monthly_usd` on its own (B7).
pub fn qualifies(sponsorships: &[Sponsorship], accounts: &[String], min_monthly_usd: u32) -> bool {
    sponsorships
        .iter()
        .any(|s| s.monthly_usd >= min_monthly_usd && accounts.iter().any(|a| a.eq_ignore_ascii_case(&s.login)))
}

/// `/api/1/user`'s `is_pro`, `is_sponsor` and `github_username`, against GitHub.
pub async fn check(db: &DatabaseConnection, user: &user::Model) -> CoreResult<SponsorStatus> {
    check_with(db, Sponsors::shared(), user).await
}

pub async fn check_with(db: &DatabaseConnection, sponsors: &Sponsors, user: &user::Model) -> CoreResult<SponsorStatus> {
    let resolution = roles::resolve_with(db, sponsors, Some(user)).await?;
    let github_username = github_links(db, user.id).await?.into_iter().next().and_then(|l| l.login);
    Ok(SponsorStatus {
        is_pro: resolution.connection_limit.is_none(),
        is_sponsor: resolution.is_sponsor,
        github_username,
        roles: resolution.roles.iter().map(|r| r.role.name.clone()).collect(),
        connection_limit: resolution.connection_limit,
    })
}

// MERGE: replace with tabby_core::oauth::github_links once the OAuth area lands
pub(crate) async fn github_links(db: &DatabaseConnection, user_id: i64) -> CoreResult<Vec<GithubLink>> {
    let rows = social_auth::Entity::find()
        .filter(social_auth::Column::UserId.eq(user_id))
        .filter(social_auth::Column::Provider.eq("github"))
        .order_by_asc(social_auth::Column::Created)
        .order_by_asc(social_auth::Column::Id)
        .all(db)
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let extra = r.extra();
            let text = |k: &str| extra.get(k).and_then(Value::as_str).map(str::to_owned);
            GithubLink { login: text("login"), access_token: text("access_token") }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(login: &str, usd: u32) -> Sponsorship {
        Sponsorship { login: login.into(), monthly_usd: usd }
    }

    #[test]
    fn each_sponsorship_on_its_own() {
        let erin = [s("eugeny", 1), s("someone", 10)];
        assert!(!qualifies(&erin, &["eugeny".into()], 5));
        assert!(qualifies(&erin, &["eugeny".into()], 1));
        assert!(qualifies(&erin, &["Someone".into()], 0));
        assert!(!qualifies(&[], &["eugeny".into()], 0));
    }
}
