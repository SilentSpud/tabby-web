//! `user`, `gateway` and `audit` commands, thin wrappers over `core::admin` (plan §3.7).
use anyhow::{Context, bail};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use clap::{Args, Subcommand};
use sea_orm::DatabaseConnection;
use serde::Serialize;
use tabby_core::admin::{self, GatewayPatch, NewGateway, PageRequest, UserFilter, UserPatch};
use tabby_core::audit::{self, Actor, ActorKind, AuditFilter};
use tabby_core::config::Settings;
use tabby_core::{CoreError, db};

#[derive(Subcommand)]
pub enum Command {
    /// Manage users
    User {
        #[command(subcommand)]
        cmd: UserCmd,
        /// Print JSON instead of text
        #[arg(long, global = true)]
        json: bool,
    },
    /// Manage connection gateways
    Gateway {
        #[command(subcommand)]
        cmd: GatewayCmd,
        #[arg(long, global = true)]
        json: bool,
    },
    /// Show the admin audit log, newest first
    Audit {
        #[command(flatten)]
        args: AuditArgs,
        #[arg(long)]
        json: bool,
    },
}

/// A user is named by username, or by numeric id when no username matches.
#[derive(Subcommand)]
pub enum UserCmd {
    /// List users
    List {
        /// Search username, email and name
        #[arg(long)]
        q: Option<String>,
        #[arg(long)]
        staff: bool,
        #[arg(long)]
        inactive: bool,
        #[command(flatten)]
        page: PageArgs,
    },
    /// Show a user with their social links and configs (never config content)
    Show { user: String },
    /// Let a user log in again
    Enable { user: String },
    /// Stop a user from logging in or syncing
    Disable { user: String },
    /// Grant or revoke admin access; `false` also revokes superuser
    SetStaff {
        user: String,
        #[arg(action = clap::ArgAction::Set)]
        value: bool,
        /// Also make the user a superuser, who can change others' staff flags
        #[arg(long)]
        superuser: bool,
    },
    /// Set the force_pro flag
    SetPro {
        user: String,
        #[arg(action = clap::ArgAction::Set)]
        value: bool,
    },
    /// Set a custom connection gateway; omit the URL to clear it
    SetGateway { user: String, url: Option<String>, token: Option<String> },
    /// Issue a new sync token and print it; desktop apps using the old one stop syncing
    RegenerateToken { user: String },
    /// Remove one social link (not the last)
    Unlink { user: String, social_id: i32 },
    /// Delete one config
    DeleteConfig { config_id: i64 },
    /// Delete a user with their configs and social links
    Delete {
        user: String,
        /// Required: there is no undo
        #[arg(long)]
        yes: bool,
    },
    /// List candidate duplicate accounts
    Duplicates {
        /// Also show what merging each pair into its suggested survivor would do, changing nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Merge LOSER into SURVIVOR: configs and social links move, LOSER is deleted
    Merge {
        loser: String,
        survivor: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Add the unique index on lower(email) once no duplicates remain
    EmailIndex {
        /// Only report whether it exists and what blocks it
        #[arg(long)]
        check: bool,
    },
}

#[derive(Subcommand)]
pub enum GatewayCmd {
    List,
    Add {
        host: String,
        #[arg(long, default_value_t = 1234)]
        port: i32,
        #[arg(long, default_value_t = 1235)]
        admin_port: i32,
        /// Plain ws:// instead of wss://
        #[arg(long)]
        insecure: bool,
        /// Add it switched off
        #[arg(long)]
        disabled: bool,
    },
    Edit {
        id: i64,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<i32>,
        #[arg(long)]
        admin_port: Option<i32>,
        #[arg(long)]
        secure: Option<bool>,
    },
    Enable {
        id: i64,
    },
    Disable {
        id: i64,
    },
    Rm {
        id: i64,
    },
    /// TLS and websocket handshake with the admin port, issuing no token: test before enabling or upgrading
    Probe {
        id: i64,
    },
}

#[derive(Args)]
pub struct PageArgs {
    #[arg(long, default_value_t = 1)]
    page: u64,
    #[arg(long, default_value_t = admin::DEFAULT_PER_PAGE)]
    per_page: u64,
}

impl PageArgs {
    fn get(&self) -> PageRequest {
        PageRequest::new(self.page, self.per_page)
    }
}

#[derive(Args)]
pub struct AuditArgs {
    /// How far back: 30m, 12h, 7d, 2w, or a date (2026-12-01)
    #[arg(long)]
    since: Option<String>,
    /// A username or id, or `cli` for command-line actions
    #[arg(long)]
    actor: Option<String>,
    /// An action (`user.merge`) or a prefix ending in a dot (`user.`)
    #[arg(long)]
    action: Option<String>,
    /// user, gateway, config or schema
    #[arg(long)]
    target_type: Option<String>,
    #[arg(long)]
    target: Option<String>,
    #[command(flatten)]
    page: PageArgs,
}

pub async fn run(cmd: Command, settings: Settings) -> anyhow::Result<()> {
    let db = db::connect(&settings.database_url).await.context("connecting to the database")?;
    let actor = Actor::cli();
    let result = match cmd {
        Command::User { cmd, json } => user(&db, &actor, cmd, json).await,
        Command::Gateway { cmd, json } => gateway(&db, &actor, &settings, cmd, json).await,
        Command::Audit { args, json } => audit_log(&db, args, json).await,
    };
    result.map_err(explain)
}

/// Spells out field errors, which `CoreError`'s Display folds into "invalid input".
fn explain(e: anyhow::Error) -> anyhow::Error {
    match e.downcast_ref::<CoreError>() {
        Some(CoreError::Invalid(fields)) => {
            let msgs: Vec<String> = fields.iter().map(|(f, m)| format!("{f}: {}", m.join(" "))).collect();
            anyhow::anyhow!(msgs.join("; "))
        }
        Some(CoreError::NotFound) => anyhow::anyhow!("not found"),
        _ => e,
    }
}

fn print_json(value: &impl Serialize) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn table(header: &[&str], rows: Vec<Vec<String>>) {
    let mut widths: Vec<usize> = header.iter().map(|h| h.len()).collect();
    for r in &rows {
        for (w, c) in widths.iter_mut().zip(r) {
            *w = (*w).max(c.chars().count());
        }
    }
    let line = |cells: Vec<String>| {
        let out: Vec<String> = cells.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect();
        println!("{}", out.join("  ").trim_end());
    };
    line(header.iter().map(|h| h.to_string()).collect());
    for r in rows {
        line(r);
    }
}

fn when(at: &DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M").to_string()
}

fn yes(b: bool) -> &'static str {
    if b { "yes" } else { "-" }
}

async fn user_id(db: &DatabaseConnection, key: &str) -> anyhow::Result<i64> {
    admin::find_user(db, key).await.map(|u| u.id).map_err(|e| match e {
        CoreError::NotFound => anyhow::anyhow!("no user {key}"),
        e => e.into(),
    })
}

async fn patch_user(
    db: &DatabaseConnection,
    actor: &Actor,
    key: &str,
    patch: UserPatch,
    json: bool,
) -> anyhow::Result<()> {
    let id = user_id(db, key).await?;
    let u = admin::update_user(db, actor, id, patch).await?;
    if json {
        return print_json(&u);
    }
    println!(
        "{}: active {}, staff {}, superuser {}, force_pro {}",
        u.username, u.is_active, u.is_staff, u.is_superuser, u.force_pro
    );
    Ok(())
}

async fn user(db: &DatabaseConnection, actor: &Actor, cmd: UserCmd, json: bool) -> anyhow::Result<()> {
    match cmd {
        UserCmd::List { q, staff, inactive, page } => {
            let filter = UserFilter { q, staff_only: staff, inactive_only: inactive };
            let p = admin::list_users(db, &filter, page.get()).await?;
            if json {
                return print_json(&p);
            }
            table(
                &["ID", "USERNAME", "EMAIL", "ACTIVE", "STAFF", "SUPER", "PRO", "CONFIGS", "PROVIDERS", "LAST LOGIN"],
                p.items
                    .iter()
                    .map(|u| {
                        vec![
                            u.id.to_string(),
                            u.username.clone(),
                            u.email.clone(),
                            yes(u.is_active).into(),
                            yes(u.is_staff).into(),
                            yes(u.is_superuser).into(),
                            yes(u.force_pro).into(),
                            u.configs.to_string(),
                            u.providers.join(","),
                            u.last_login.as_ref().map(when).unwrap_or_else(|| "never".into()),
                        ]
                    })
                    .collect(),
            );
            println!("page {} of {}, {} users", p.page, p.pages(), p.total);
        }
        UserCmd::Show { user } => {
            let d = admin::get_user(db, user_id(db, &user).await?).await?;
            if json {
                return print_json(&d);
            }
            let s = &d.summary;
            println!("id           {}", s.id);
            println!("username     {}", s.username);
            println!("email        {}", s.email);
            println!("name         {} {}", s.first_name, s.last_name);
            println!("active       {}", s.is_active);
            println!("staff        {} (superuser {})", s.is_staff, s.is_superuser);
            println!("force_pro    {}", s.force_pro);
            println!("joined       {}", when(&s.date_joined));
            println!("last login   {}", s.last_login.as_ref().map(when).unwrap_or_else(|| "never".into()));
            println!("app version  {}", d.active_version.as_deref().unwrap_or("-"));
            println!(
                "gateway      {}{}",
                d.custom_connection_gateway.as_deref().unwrap_or("-"),
                if d.has_custom_gateway_token { " (with token)" } else { "" }
            );
            let names: Vec<&str> = d.roles.iter().map(|r| r.role.name.as_str()).collect();
            let limit = d.connection_limit.map_or_else(|| "unlimited".to_owned(), |n| format!("{n} connections"));
            println!("roles        {} ({limit}; `tabby role explain` says why)", names.join(", "));
            println!("\nsocial links");
            table(
                &["ID", "PROVIDER", "UID", "LINKED"],
                d.social
                    .iter()
                    .map(|l| vec![l.id.to_string(), l.provider.clone(), l.uid.clone(), when(&l.created)])
                    .collect(),
            );
            println!("\nconfigs");
            table(
                &["ID", "NAME", "SIZE", "VERSION", "MODIFIED", "ACTIVE"],
                d.configs
                    .iter()
                    .map(|c| {
                        vec![
                            c.id.to_string(),
                            c.name.clone(),
                            c.size.to_string(),
                            c.last_used_with_version.clone().unwrap_or_default(),
                            when(&c.modified_at),
                            yes(c.active).into(),
                        ]
                    })
                    .collect(),
            );
        }
        UserCmd::Enable { user } => {
            patch_user(db, actor, &user, UserPatch { is_active: Some(true), ..Default::default() }, json).await?
        }
        UserCmd::Disable { user } => {
            patch_user(db, actor, &user, UserPatch { is_active: Some(false), ..Default::default() }, json).await?
        }
        UserCmd::SetStaff { user, value, superuser } => {
            if superuser && !value {
                bail!("--superuser only goes with true; false already revokes it");
            }
            let patch = UserPatch {
                is_staff: Some(value),
                is_superuser: if superuser { Some(true) } else { None },
                ..Default::default()
            };
            patch_user(db, actor, &user, patch, json).await?
        }
        UserCmd::SetPro { user, value } => {
            patch_user(db, actor, &user, UserPatch { force_pro: Some(value), ..Default::default() }, json).await?
        }
        UserCmd::SetGateway { user, url, token } => {
            if url.is_none() && token.is_some() {
                bail!("a token needs a gateway URL");
            }
            let patch = UserPatch {
                custom_connection_gateway: Some(url.clone()),
                custom_connection_gateway_token: Some(token),
                ..Default::default()
            };
            patch_user(db, actor, &user, patch, json).await?
        }
        UserCmd::RegenerateToken { user } => {
            let token = admin::regenerate_token(db, actor, user_id(db, &user).await?).await?;
            // The admin asked for it, to hand to the user; printed, never logged
            if json {
                return print_json(&serde_json::json!({ "config_sync_token": token }));
            }
            println!("{token}");
        }
        UserCmd::Unlink { user, social_id } => {
            admin::unlink_social(db, actor, user_id(db, &user).await?, social_id).await?;
            println!("unlinked social link {social_id}");
        }
        UserCmd::DeleteConfig { config_id } => {
            admin::delete_config(db, actor, config_id).await?;
            println!("deleted config {config_id}");
        }
        UserCmd::Delete { user, yes } => {
            let d = admin::get_user(db, user_id(db, &user).await?).await?;
            if !yes {
                bail!(
                    "this deletes {} with {} configs and {} social links; repeat with --yes",
                    d.summary.username,
                    d.configs.len(),
                    d.social.len()
                );
            }
            admin::delete_user(db, actor, d.summary.id).await?;
            println!("deleted {}", d.summary.username);
        }
        UserCmd::Duplicates { dry_run } => {
            let pairs = admin::find_duplicates(db).await?;
            let mut reports = Vec::new();
            if dry_run {
                for p in &pairs {
                    let loser = if p.suggested_survivor == p.a.id { p.b.id } else { p.a.id };
                    reports.push(admin::merge_users(db, actor, loser, p.suggested_survivor, true).await?);
                }
            }
            if json {
                return print_json(&serde_json::json!({ "pairs": pairs, "dry_run_merges": reports }));
            }
            if pairs.is_empty() {
                println!("no duplicate candidates");
            }
            for (i, p) in pairs.iter().enumerate() {
                let reasons: Vec<String> = p
                    .reasons
                    .iter()
                    .map(|r| match r {
                        admin::DuplicateReason::SameEmail { email } => format!("same email {email}"),
                        admin::DuplicateReason::SameNameSameProvider { name, provider } => {
                            format!("same name \"{name}\" on {provider}")
                        }
                    })
                    .collect();
                println!("{}. {}", i + 1, reasons.join("; "));
                for u in [&p.a, &p.b] {
                    println!(
                        "   {} {} <{}> configs {} via {} last login {}{}",
                        u.id,
                        u.username,
                        u.email,
                        u.configs,
                        if u.providers.is_empty() { "-".into() } else { u.providers.join(",") },
                        u.last_login.as_ref().map(when).unwrap_or_else(|| "never".into()),
                        if u.id == p.suggested_survivor { "  <- suggested survivor" } else { "" }
                    );
                }
                if let Some(r) = reports.get(i) {
                    print_merge(r);
                }
            }
        }
        UserCmd::Merge { loser, survivor, dry_run } => {
            let r = admin::merge_users(db, actor, user_id(db, &loser).await?, user_id(db, &survivor).await?, dry_run)
                .await?;
            if json {
                return print_json(&r);
            }
            print_merge(&r);
        }
        UserCmd::EmailIndex { check } => {
            if !check {
                admin::create_email_index(db, actor).await?;
            }
            let s = admin::email_index_status(db).await?;
            if json {
                return print_json(&s);
            }
            println!("{} {}", admin::EMAIL_INDEX, if s.exists { "exists" } else { "does not exist" });
            for c in &s.collisions {
                let ids: Vec<String> = c.user_ids.iter().map(i64::to_string).collect();
                println!("  {} is shared by users {}", c.email, ids.join(", "));
            }
            if !s.exists && s.collisions.is_empty() {
                println!("  nothing blocks it: run `tabby user email-index`");
            }
        }
    }
    Ok(())
}

fn print_merge(r: &admin::MergeReport) {
    let verb = if r.dry_run { "would merge" } else { "merged" };
    println!("   {verb} {} ({}) into {} ({})", r.loser.username, r.loser.id, r.survivor.username, r.survivor.id);
    for c in &r.configs_moved {
        match &c.renamed_to {
            Some(n) => println!("     config {} \"{}\" moves, renamed \"{n}\"", c.id, c.name),
            None => println!("     config {} \"{}\" moves", c.id, c.name),
        }
    }
    for (id, provider) in &r.social_links_moved {
        println!("     social link {id} ({provider}) moves");
    }
    for name in &r.role_grants_moved {
        println!("     role {name}, granted by hand, moves");
    }
    println!("     survivor's active config: {}", r.survivor_active_config.map_or("none".into(), |id| id.to_string()));
    let lost: Vec<&str> =
        [("staff", r.loser.is_staff), ("superuser", r.loser.is_superuser), ("force_pro", r.loser.force_pro)]
            .into_iter()
            .filter(|(_, on)| *on)
            .map(|(n, _)| n)
            .collect();
    if !lost.is_empty() {
        println!("     not carried over from the loser: {}", lost.join(", "));
    }
    // Dead once the loser is gone, so safe to show: its owner's desktop app needs the survivor's token instead
    println!("     desktop apps syncing with token {} must switch to the survivor's", r.loser_sync_token);
}

async fn gateway(
    db: &DatabaseConnection,
    actor: &Actor,
    settings: &Settings,
    cmd: GatewayCmd,
    json: bool,
) -> anyhow::Result<()> {
    let edit = |id, patch| admin::edit_gateway(db, actor, id, patch);
    let g = match cmd {
        GatewayCmd::List => {
            let list = admin::list_gateways(db).await?;
            if json {
                return print_json(&list);
            }
            table(
                &["ID", "HOST", "PORT", "ADMIN PORT", "SECURE", "ENABLED"],
                list.iter()
                    .map(|g| {
                        vec![
                            g.id.to_string(),
                            g.host.clone(),
                            g.port.to_string(),
                            g.admin_port.to_string(),
                            yes(g.secure).into(),
                            yes(g.enabled).into(),
                        ]
                    })
                    .collect(),
            );
            return Ok(());
        }
        GatewayCmd::Add { host, port, admin_port, insecure, disabled } => {
            let new = NewGateway { host, port, admin_port, secure: !insecure, enabled: !disabled };
            admin::add_gateway(db, actor, new).await?
        }
        GatewayCmd::Edit { id, host, port, admin_port, secure } => {
            edit(id, GatewayPatch { host, port, admin_port, secure, enabled: None }).await?
        }
        GatewayCmd::Enable { id } => edit(id, GatewayPatch { enabled: Some(true), ..Default::default() }).await?,
        GatewayCmd::Disable { id } => edit(id, GatewayPatch { enabled: Some(false), ..Default::default() }).await?,
        GatewayCmd::Probe { id } => {
            let p = admin::probe_gateway(db, actor, &settings.gateway_tls, id).await?;
            if json {
                return print_json(&p);
            }
            match &p.error {
                None => {
                    println!("gateway {id} ({}:{}) answered in {} ms", p.gateway.host, p.gateway.admin_port, p.millis)
                }
                Some(e) => bail!(
                    "gateway {id} ({}:{}) failed after {} ms: {e}",
                    p.gateway.host,
                    p.gateway.admin_port,
                    p.millis
                ),
            }
            return Ok(());
        }
        GatewayCmd::Rm { id } => {
            admin::remove_gateway(db, actor, id).await?;
            println!("removed gateway {id}");
            return Ok(());
        }
    };
    if json {
        return print_json(&g);
    }
    println!(
        "gateway {}: {}:{} (admin {}), {}, {}",
        g.id,
        g.host,
        g.port,
        g.admin_port,
        if g.secure { "secure" } else { "insecure" },
        if g.enabled { "enabled" } else { "disabled" }
    );
    Ok(())
}

fn parse_since(s: &str) -> anyhow::Result<DateTime<Utc>> {
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Ok(d.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc());
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(t.with_timezone(&Utc));
    }
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: i64 = n.parse().with_context(|| format!("can't read --since {s}"))?;
    let ago = match unit {
        "m" => Duration::minutes(n),
        "h" => Duration::hours(n),
        "d" => Duration::days(n),
        "w" => Duration::weeks(n),
        _ => bail!("can't read --since {s}: use 30m, 12h, 7d, 2w or a date"),
    };
    Ok(Utc::now() - ago)
}

async fn audit_log(db: &DatabaseConnection, a: AuditArgs, json: bool) -> anyhow::Result<()> {
    let mut filter = AuditFilter {
        action: a.action,
        target_type: a.target_type,
        target_id: a.target,
        since: a.since.as_deref().map(parse_since).transpose()?,
        ..Default::default()
    };
    match a.actor.as_deref() {
        Some("cli") => filter.actor_kind = Some(ActorKind::Cli),
        // A deleted actor has no username left, but their id still matches
        Some(key) => {
            filter.actor_id = Some(match user_id(db, key).await {
                Ok(id) => id,
                Err(_) => key.parse().with_context(|| format!("no user {key}"))?,
            })
        }
        None => {}
    }
    let p = audit::list(db, &filter, a.page.get()).await?;
    if json {
        return print_json(&p);
    }
    table(
        &["WHEN", "ACTOR", "ACTION", "TARGET", "DETAIL"],
        p.items
            .iter()
            .map(|e| {
                let actor = match (e.actor_kind.as_str(), &e.actor_name, e.actor_id) {
                    ("cli", _, _) => "cli".to_owned(),
                    (_, Some(name), _) => name.clone(),
                    (_, None, Some(id)) => format!("#{id}"),
                    _ => "?".to_owned(),
                };
                let target = format!("{} {}", e.target_type, e.target_id.as_deref().unwrap_or(""));
                vec![when(&e.at), actor, e.action.clone(), target.trim_end().to_owned(), e.detail.to_string()]
            })
            .collect(),
    );
    println!("page {} of {}, {} entries", p.page, p.pages(), p.total);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn since() {
        let now = Utc::now();
        let d = parse_since("7d").unwrap();
        assert!((now - d - Duration::days(7)).num_seconds().abs() < 5);
        assert_eq!(parse_since("2026-12-01").unwrap().to_rfc3339(), "2026-12-01T00:00:00+00:00");
        assert!(parse_since("7y").is_err());
        assert!(parse_since("d").is_err());
    }

    #[test]
    fn commands_parse() {
        let parse = |args: &[&str]| crate::cli::Cli::try_parse_from(args.iter().copied()).map(|_| ());
        parse(&["tabby", "user", "set-staff", "alice", "true", "--superuser"]).unwrap();
        parse(&["tabby", "user", "merge", "old", "new", "--dry-run", "--json"]).unwrap();
        parse(&["tabby", "user", "duplicates", "--dry-run"]).unwrap();
        parse(&["tabby", "gateway", "add", "gw.example", "--port", "9000", "--insecure"]).unwrap();
        parse(&["tabby", "gateway", "edit", "3", "--secure", "false"]).unwrap();
        parse(&["tabby", "audit", "--since", "7d", "--actor", "cli", "--action", "user."]).unwrap();
        assert!(parse(&["tabby", "user", "set-staff", "alice", "maybe"]).is_err());
    }
}
