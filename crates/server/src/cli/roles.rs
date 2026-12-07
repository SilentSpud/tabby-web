//! `tabby role ...`: roles, rules and manual grants (plan §3.9).
use anyhow::{Context, bail};
use clap::Subcommand;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use tabby_core::config::Settings;
use tabby_core::entities::user;
use tabby_core::roles::{self, Reason, RoleFields, RuleKind, Seeded};
use tabby_core::{CoreError, db, gateways};

const GRANTED_BY: &str = "cli";

#[derive(Subcommand)]
pub enum Command {
    /// Manage roles and connection limits
    #[command(alias = "roles")]
    Role {
        #[command(subcommand)]
        cmd: RoleCommand,
    },
}

#[derive(Subcommand)]
pub enum RoleCommand {
    /// List roles with their rules
    List,
    /// Create a role
    Add {
        name: String,
        /// Simultaneous connections; unlimited when left out
        #[arg(long)]
        max_connections: Option<u32>,
        /// Make it the role everyone has
        #[arg(long)]
        default: bool,
        #[arg(long, default_value = "")]
        description: String,
        /// Shown in the upgrade dialog to users this role would help
        #[arg(long, default_value = "")]
        upgrade_text: String,
        #[arg(long, default_value = "")]
        upgrade_url: String,
    },
    /// Change a role; options left out keep their value
    Edit {
        name: String,
        #[arg(long)]
        rename: Option<String>,
        #[arg(long, conflicts_with = "unlimited")]
        max_connections: Option<u32>,
        #[arg(long)]
        unlimited: bool,
        /// Make it the default role (there is always exactly one)
        #[arg(long)]
        default: bool,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        upgrade_text: Option<String>,
        #[arg(long)]
        upgrade_url: Option<String>,
    },
    /// Delete a role with its rules and grants
    Rm { name: String },
    /// Add or remove the rules that give a role
    Rule {
        #[command(subcommand)]
        cmd: RuleCommand,
    },
    /// Give a user a role by hand
    Grant { user: String, role: String },
    /// Take back a role given by hand
    Revoke { user: String, role: String },
    /// Show a user's roles, why they hold each, and their connection limit
    Explain { user: String },
}

#[derive(Subcommand)]
pub enum RuleCommand {
    Add {
        role: String,
        #[command(subcommand)]
        kind: RuleSpec,
    },
    Rm { id: i64 },
}

#[derive(Subcommand)]
pub enum RuleSpec {
    /// A recurring GitHub sponsorship of one of the accounts, at the minimum or more
    GithubSponsor {
        #[arg(long, value_delimiter = ',', required = true)]
        accounts: Vec<String>,
        /// Monthly USD of that one sponsorship
        #[arg(long, default_value_t = 0)]
        min: u32,
    },
    /// Membership of a group in the provider's groups claim, as stored at the user's last login
    OidcGroup {
        #[arg(long, default_value = "oidc")]
        provider: String,
        #[arg(long)]
        group: String,
    },
    /// Users with is_staff
    Staff,
    /// Every signed-in user
    LoggedIn,
}

impl From<RuleSpec> for RuleKind {
    fn from(spec: RuleSpec) -> Self {
        match spec {
            RuleSpec::GithubSponsor { accounts, min } => RuleKind::GithubSponsor { accounts, min_monthly_usd: min },
            RuleSpec::OidcGroup { provider, group } => RuleKind::OidcGroup { provider, group },
            RuleSpec::Staff => RuleKind::Staff,
            RuleSpec::LoggedIn => RuleKind::LoggedIn,
        }
    }
}

/// At server start: gateway TLS warnings, and roles seeded from the environment the first time.
pub async fn startup(conn: &DatabaseConnection, settings: &Settings) {
    for warning in gateways::startup_warnings(&settings.gateway_tls) {
        tracing::warn!("{warning}");
    }
    match roles::seed_from_settings(conn, settings).await {
        Ok(Seeded::Created { roles, force_pro_grants }) => tracing::info!(
            "seeded roles {} from the environment; {force_pro_grants} force_pro users were granted {}",
            roles.join(", "),
            roles::UNLIMITED
        ),
        Ok(Seeded::AlreadyConfigured) => {
            if !settings.github_eligible_sponsorships.is_empty() || settings.github_sponsors_min_payment.is_some() {
                tracing::info!(
                    "GITHUB_ELIGIBLE_SPONSORSHIPS and GITHUB_SPONSORS_MIN_PAYMENT are ignored now that roles exist; \
                     manage them with `tabby role`"
                );
            }
        }
        Err(e) => tracing::error!("seeding roles failed: {e}"),
    }
}

pub async fn run(cmd: Command, settings: Settings) -> anyhow::Result<()> {
    let Command::Role { cmd } = cmd;
    let conn = db::connect(&settings.database_url).await?;
    roles::seed_from_settings(&conn, &settings).await.map_err(explain).context("is the database migrated? run `tabby migrate`")?;
    // MERGE: write an audit row for each change below once core::audit lands
    match cmd {
        RoleCommand::List => list(&conn).await?,
        RoleCommand::Add { name, max_connections, default, description, upgrade_text, upgrade_url } => {
            let fields = RoleFields { name, description, max_connections, upgrade_text, upgrade_url, is_default: default };
            let role = roles::create(&conn, fields).await.map_err(explain)?;
            println!("added role {} ({})", role.name, limit(role.max_connections));
        }
        RoleCommand::Edit { name, rename, max_connections, unlimited, default, description, upgrade_text, upgrade_url } => {
            let role = roles::find(&conn, &name).await.map_err(|e| not_found(e, "role", &name))?;
            let fields = RoleFields {
                name: rename.unwrap_or(role.name),
                description: description.unwrap_or(role.description),
                max_connections: if unlimited {
                    None
                } else {
                    max_connections.or(role.max_connections.map(|n| u32::try_from(n).unwrap_or(0)))
                },
                upgrade_text: upgrade_text.unwrap_or(role.upgrade_text),
                upgrade_url: upgrade_url.unwrap_or(role.upgrade_url),
                is_default: default || role.is_default,
            };
            let role = roles::update(&conn, role.id, fields).await.map_err(explain)?;
            println!("updated role {} ({})", role.name, limit(role.max_connections));
        }
        RoleCommand::Rm { name } => {
            let role = roles::find(&conn, &name).await.map_err(|e| not_found(e, "role", &name))?;
            roles::remove(&conn, role.id).await.map_err(explain)?;
            println!("removed role {}", role.name);
        }
        RoleCommand::Rule { cmd: RuleCommand::Add { role, kind } } => {
            let r = roles::find(&conn, &role).await.map_err(|e| not_found(e, "role", &role))?;
            let rule = roles::add_rule(&conn, r.id, kind.into()).await.map_err(explain)?;
            println!("added rule {} to {}: {}", rule.id, r.name, describe(&rule.kind));
        }
        RoleCommand::Rule { cmd: RuleCommand::Rm { id } } => {
            let rule = roles::remove_rule(&conn, id).await.map_err(|e| not_found(e, "rule", &id.to_string()))?;
            println!("removed rule {id}: {}", describe(&rule.kind));
        }
        RoleCommand::Grant { user, role } => {
            let (u, r) = (find_user(&conn, &user).await?, roles::find(&conn, &role).await.map_err(|e| not_found(e, "role", &role))?);
            if roles::grant(&conn, u.id, r.id, GRANTED_BY).await.map_err(explain)? {
                println!("granted {} to {}", r.name, u.username);
            } else {
                println!("{} already had {} by hand", u.username, r.name);
            }
        }
        RoleCommand::Revoke { user, role } => {
            let (u, r) = (find_user(&conn, &user).await?, roles::find(&conn, &role).await.map_err(|e| not_found(e, "role", &role))?);
            if roles::revoke(&conn, u.id, r.id).await.map_err(explain)? {
                println!("revoked {} from {}", r.name, u.username);
            } else {
                bail!("{} has no manual grant of {} (roles from rules can't be revoked)", u.username, r.name);
            }
        }
        RoleCommand::Explain { user } => {
            let u = find_user(&conn, &user).await?;
            let resolution = roles::resolve(&conn, Some(&u)).await.map_err(explain)?;
            println!("{}: {}", u.username, limit(resolution.connection_limit.map(|n| n as i32)));
            for held in &resolution.roles {
                let why: Vec<String> = held
                    .reasons
                    .iter()
                    .map(|r| match r {
                        Reason::Default => "default role".to_owned(),
                        Reason::Rule(rule) => format!("rule {}: {}", rule.id, describe(&rule.kind)),
                        Reason::Grant { granted_by } => format!("granted by {granted_by}"),
                    })
                    .collect();
                println!("  {} ({}): {}", held.role.name, limit(held.role.max_connections), why.join("; "));
            }
            for option in roles::upgrade_options(&conn, &resolution).await.map_err(explain)? {
                println!("  could get {} ({})", option.name, limit(option.max_connections));
            }
        }
    }
    Ok(())
}

async fn list(conn: &DatabaseConnection) -> anyhow::Result<()> {
    for info in roles::list(conn).await.map_err(explain)? {
        let r = &info.role;
        let default = if r.is_default { ", default" } else { "" };
        println!("{} ({}{default}, {} granted by hand)", r.name, limit(r.max_connections), info.grants);
        if !r.description.is_empty() {
            println!("  {}", r.description);
        }
        for rule in &info.rules {
            println!("  rule {}: {}", rule.id, describe(&rule.kind));
        }
    }
    Ok(())
}

fn limit(max: Option<i32>) -> String {
    match max {
        Some(n) => format!("{n} connections"),
        None => "unlimited".to_owned(),
    }
}

fn describe(kind: &RuleKind) -> String {
    match kind {
        RuleKind::GithubSponsor { accounts, min_monthly_usd } => {
            format!("GitHub sponsor of {} at ${min_monthly_usd}/month or more", accounts.join(" or "))
        }
        RuleKind::OidcGroup { provider, group } => format!("member of {group} at {provider}"),
        RuleKind::Staff => "staff".to_owned(),
        RuleKind::LoggedIn => "signed in".to_owned(),
    }
}

async fn find_user(conn: &DatabaseConnection, name: &str) -> anyhow::Result<user::Model> {
    user::Entity::find()
        .filter(user::Column::Username.eq(name))
        .one(conn)
        .await?
        .with_context(|| format!("no user named {name:?}"))
}

fn not_found(e: CoreError, what: &str, name: &str) -> anyhow::Error {
    match e {
        CoreError::NotFound => anyhow::anyhow!("no {what} {name:?}"),
        other => explain(other),
    }
}

/// Field errors as `field: message` instead of "invalid input".
fn explain(e: CoreError) -> anyhow::Error {
    match e {
        CoreError::Invalid(fields) => anyhow::anyhow!(
            "{}",
            fields.iter().map(|(f, msgs)| format!("{f}: {}", msgs.join(" "))).collect::<Vec<_>>().join("; ")
        ),
        other => other.into(),
    }
}
