//! Roles against a real database: SQLite always; MariaDB and Postgres when `TABBY_TEST_ROLES_DATABASES` lists
//! URLs (comma-separated) of Django-migrated copies whose names start with `roles_`. Those get their role tables
//! dropped and m0004 re-run.
use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, ConnectionTrait, DatabaseConnection, EntityTrait, PaginatorTrait};
use tabby_core::config::Settings;
use tabby_core::entities::{social_auth, user};
use tabby_core::roles::{self, Reason, RoleFields, RuleKind, Seeded};
use tabby_core::sponsors::Sponsors;
use tabby_core::{CoreError, db, util};

fn settings(eligible: &str) -> Settings {
    let env = [("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k"), ("GITHUB_ELIGIBLE_SPONSORSHIPS", eligible)];
    Settings::from_env(&|k| env.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_owned())).unwrap()
}

async fn add_user(db: &DatabaseConnection, name: &str, staff: bool, force_pro: bool) -> user::Model {
    let now = util::now();
    user::ActiveModel {
        password: Set(util::unusable_password()),
        is_superuser: Set(false),
        username: Set(format!("{name}-{}", util::random_string(6))),
        first_name: Set(String::new()),
        last_name: Set(String::new()),
        email: Set(String::new()),
        is_staff: Set(staff),
        is_active: Set(true),
        date_joined: Set(now),
        created_at: Set(now),
        modified_at: Set(now),
        config_sync_token: Set(util::new_sync_token()),
        force_pro: Set(force_pro),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
}

async fn link(db: &DatabaseConnection, user_id: i64, provider: &str, extra: serde_json::Value) {
    let now = util::now();
    social_auth::ActiveModel {
        provider: Set(provider.into()),
        uid: Set(util::random_string(12)),
        extra_data: Set(extra.to_string()),
        user_id: Set(user_id),
        created: Set(now),
        modified: Set(now),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
}

async fn connect(url: &str) -> DatabaseConnection {
    let conn = db::connect(url).await.unwrap();
    if !url.starts_with("sqlite") {
        assert!(url.rsplit('/').next().unwrap().starts_with("roles_"), "refusing to reset {url}");
        for t in ["tabby_user_role", "tabby_role_rule", "tabby_role"] {
            conn.execute_unprepared(&format!("DROP TABLE IF EXISTS {t}")).await.unwrap();
        }
        conn.execute_unprepared("DELETE FROM seaql_migrations WHERE version = 'm0004_roles'").await.ok();
    }
    db::migrate(&conn).await.unwrap();
    conn
}

fn names(r: &roles::Resolution) -> Vec<&str> {
    r.roles.iter().map(|r| r.role.name.as_str()).collect()
}

async fn exercise(url: &str) {
    let db = connect(url).await;
    let sponsors = Sponsors::new("http://127.0.0.1:9/unused");
    let pro = add_user(&db, "pro", false, true).await;
    let staff = add_user(&db, "staff", true, false).await;
    let plain = add_user(&db, "plain", false, false).await;

    // Nothing configured yet: unlimited, as upstream without GITHUB_ELIGIBLE_SPONSORSHIPS
    let r = roles::resolve_with(&db, &sponsors, Some(&plain)).await.unwrap();
    assert_eq!(r.connection_limit, None);

    let seeded = roles::seed_from_settings(&db, &settings("eugeny")).await.unwrap();
    let Seeded::Created { roles: created, force_pro_grants } = seeded else { panic!("{seeded:?}") };
    assert_eq!(created, ["Everyone", "Sponsor", "Unlimited"]);
    assert!(force_pro_grants >= 1);
    assert_eq!(roles::seed_from_settings(&db, &settings("")).await.unwrap(), Seeded::AlreadyConfigured);

    let anon = roles::resolve_with(&db, &sponsors, None).await.unwrap();
    assert_eq!((names(&anon), anon.connection_limit), (vec!["Everyone"], Some(3)));
    let r = roles::resolve_with(&db, &sponsors, Some(&plain)).await.unwrap();
    assert_eq!(r.connection_limit, Some(3));
    assert!(r.allows_another(2) && !r.allows_another(3));
    assert_eq!(
        roles::upgrade_options(&db, &r).await.unwrap().iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["Sponsor"]
    );
    let r = roles::resolve_with(&db, &sponsors, Some(&pro)).await.unwrap();
    assert_eq!((names(&r), r.connection_limit), (vec!["Everyone", "Unlimited"], None));
    assert_eq!(r.roles[1].reasons, [Reason::Grant { granted_by: roles::FORCE_PRO_GRANTOR.into() }]);

    // Staff and OIDC group rules; the most generous limit wins
    let ops = roles::create(&db, RoleFields { name: "Ops".into(), max_connections: Some(10), ..Default::default() })
        .await
        .unwrap();
    assert!(!ops.is_default);
    let staff_rule = roles::add_rule(&db, ops.id, RuleKind::Staff).await.unwrap();
    let power =
        roles::create(&db, RoleFields { name: "Power".into(), max_connections: Some(20), ..Default::default() })
            .await
            .unwrap();
    roles::add_rule(&db, power.id, RuleKind::OidcGroup { provider: "oidc".into(), group: "power".into() })
        .await
        .unwrap();
    link(&db, staff.id, "oidc", serde_json::json!({ "groups": ["power", "other"] })).await;
    link(&db, plain.id, "oidc", serde_json::json!({ "groups": ["other"] })).await;
    let r = roles::resolve_with(&db, &sponsors, Some(&staff)).await.unwrap();
    assert_eq!((names(&r), r.connection_limit), (vec!["Everyone", "Ops", "Power"], Some(20)));
    assert_eq!(r.roles[1].reasons, [Reason::Rule(staff_rule.clone())]);
    let preview =
        roles::preview(&db, &sponsors, &RuleKind::OidcGroup { provider: "oidc".into(), group: "power".into() })
            .await
            .unwrap();
    assert_eq!(preview.iter().map(|u| u.id).collect::<Vec<_>>(), [staff.id]);

    // Grants
    assert!(roles::grant(&db, plain.id, ops.id, "cli").await.unwrap());
    assert!(!roles::grant(&db, plain.id, ops.id, "cli").await.unwrap());
    assert_eq!(roles::resolve_with(&db, &sponsors, Some(&plain)).await.unwrap().connection_limit, Some(10));
    assert!(roles::revoke(&db, plain.id, ops.id).await.unwrap());
    assert!(!roles::revoke(&db, plain.id, ops.id).await.unwrap());

    // Exactly one default, which can't be removed or unset
    let everyone = roles::find(&db, "Everyone").await.unwrap();
    assert!(matches!(roles::remove(&db, everyone.id).await, Err(CoreError::Invalid(_))));
    let mut fields = RoleFields { name: "Everyone".into(), max_connections: Some(3), ..Default::default() };
    assert!(matches!(roles::update(&db, everyone.id, fields.clone()).await, Err(CoreError::Invalid(_))));
    fields = RoleFields { name: "Ops".into(), max_connections: Some(10), is_default: true, ..Default::default() };
    roles::update(&db, ops.id, fields).await.unwrap();
    let defaults: Vec<_> = roles::list(&db).await.unwrap().into_iter().filter(|r| r.role.is_default).collect();
    assert_eq!(defaults.len(), 1);
    assert_eq!(defaults[0].role.name, "Ops");
    assert!(matches!(
        roles::create(&db, RoleFields { name: "Ops".into(), ..Default::default() }).await,
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        roles::create(&db, RoleFields { name: "X".into(), upgrade_url: "javascript:x".into(), ..Default::default() })
            .await,
        Err(CoreError::Invalid(_))
    ));

    // Removing a role takes its rules and grants with it
    roles::grant(&db, plain.id, power.id, "cli").await.unwrap();
    roles::grant(&db, staff.id, power.id, "cli").await.unwrap();
    let grants = |list: &[roles::RoleInfo], id| list.iter().find(|r| r.role.id == id).unwrap().grants;
    let list = roles::list(&db).await.unwrap();
    assert_eq!((grants(&list, power.id), grants(&list, ops.id)), (2, 0));
    roles::remove(&db, power.id).await.unwrap();
    assert_eq!(roles::rule::Entity::find().all(&db).await.unwrap().iter().filter(|r| r.role_id == power.id).count(), 0);
    assert_eq!(roles::grant::Entity::find_by_id((plain.id, power.id)).count(&db).await.unwrap(), 0);
    roles::remove_rule(&db, staff_rule.id).await.unwrap();
    assert!(matches!(roles::remove_rule(&db, staff_rule.id).await, Err(CoreError::NotFound)));
}

#[tokio::test]
async fn roles_on_sqlite() {
    exercise("sqlite::memory:").await;
}

#[tokio::test]
async fn roles_on_other_dialects() {
    let Ok(urls) = std::env::var("TABBY_TEST_ROLES_DATABASES") else { return };
    for url in urls.split(',').map(str::trim).filter(|u| !u.is_empty()) {
        exercise(url).await;
    }
}

#[tokio::test]
async fn seed_without_sponsors() {
    let db = connect("sqlite::memory:").await;
    let s = settings("");
    assert_eq!(
        roles::seed_from_settings(&db, &s).await.unwrap(),
        Seeded::Created { roles: vec!["Everyone".into(), "Unlimited".into()], force_pro_grants: 0 }
    );
    let r = roles::resolve(&db, None).await.unwrap();
    assert_eq!((names(&r), r.connection_limit), (vec!["Everyone"], None));
}
