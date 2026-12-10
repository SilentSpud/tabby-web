use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
};

use super::*;
use crate::CoreError;
use crate::audit::{self, Actor, ActorKind, AuditFilter};
use crate::entities::{config, social_auth, user};
use crate::{db, util};

async fn setup() -> DatabaseConnection {
    let conn = db::connect("sqlite::memory:").await.unwrap();
    db::migrate(&conn).await.unwrap();
    conn
}

async fn add_user(db: &DatabaseConnection, username: &str, email: &str) -> user::Model {
    let now = util::now();
    user::ActiveModel {
        password: Set(util::unusable_password()),
        last_login: Set(None),
        is_superuser: Set(false),
        username: Set(username.to_owned()),
        first_name: Set(String::new()),
        last_name: Set(String::new()),
        email: Set(email.to_owned()),
        is_staff: Set(false),
        is_active: Set(true),
        date_joined: Set(now),
        active_version: Set(None),
        custom_connection_gateway: Set(None),
        custom_connection_gateway_token: Set(None),
        created_at: Set(now),
        modified_at: Set(now),
        active_config_id: Set(None),
        config_sync_token: Set(util::new_sync_token()),
        force_pro: Set(false),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
}

async fn set_user(db: &DatabaseConnection, u: &user::Model, f: impl FnOnce(&mut user::ActiveModel)) -> user::Model {
    let mut am: user::ActiveModel = u.clone().into();
    f(&mut am);
    am.update(db).await.unwrap()
}

async fn add_config(db: &DatabaseConnection, user_id: i64, name: &str) -> config::Model {
    let now = util::now();
    config::ActiveModel {
        content: Set("{\"secret\": \"do not leak\"}".into()),
        last_used_with_version: Set(Some("1.0.200".into())),
        created_at: Set(now),
        modified_at: Set(now),
        user_id: Set(user_id),
        name: Set(name.to_owned()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
}

async fn add_social(db: &DatabaseConnection, user_id: i64, provider: &str, uid: &str) -> social_auth::Model {
    let now = util::now();
    social_auth::ActiveModel {
        provider: Set(provider.to_owned()),
        uid: Set(uid.to_owned()),
        extra_data: Set("{\"access_token\": \"gho_x\"}".into()),
        user_id: Set(user_id),
        created: Set(now),
        modified: Set(now),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
}

async fn audit_rows(db: &DatabaseConnection) -> Vec<audit::entity::Model> {
    audit::AuditLog::find().all(db).await.unwrap()
}

fn staff_actor(u: &user::Model) -> Actor {
    Actor { id: Some(u.id), kind: ActorKind::Web, is_superuser: false }
}

#[tokio::test]
async fn web_actor_needs_active_staff() {
    let db = setup().await;
    let u = add_user(&db, "alice", "").await;
    assert!(matches!(Actor::web(&u), Err(CoreError::Forbidden)));
    let u = set_user(&db, &u, |am| am.is_staff = Set(true)).await;
    assert!(Actor::web(&u).is_ok());
    let u = set_user(&db, &u, |am| am.is_active = Set(false)).await;
    assert!(Actor::web(&u).is_err());
}

#[tokio::test]
async fn staff_changes_need_a_superuser() {
    let db = setup().await;
    let admin = add_user(&db, "admin", "").await;
    let target = add_user(&db, "bob", "").await;
    let staff = staff_actor(&admin);

    let patch = UserPatch { is_staff: Some(true), ..Default::default() };
    assert!(matches!(update_user(&db, &staff, target.id, patch.clone()).await, Err(CoreError::Forbidden)));
    // Staff may still change other flags
    let s =
        update_user(&db, &staff, target.id, UserPatch { force_pro: Some(true), ..Default::default() }).await.unwrap();
    assert!(s.force_pro);

    let s = update_user(&db, &Actor::cli(), target.id, UserPatch { is_superuser: Some(true), ..Default::default() })
        .await
        .unwrap();
    assert!(s.is_staff && s.is_superuser, "superuser implies staff");
    // Now a superuser, the target is out of plain staff's reach altogether
    let r = update_user(&db, &staff, target.id, UserPatch { force_pro: Some(false), ..Default::default() }).await;
    assert!(matches!(r, Err(CoreError::Forbidden)));
    let s = update_user(&db, &Actor::cli(), target.id, UserPatch { is_staff: Some(false), ..Default::default() })
        .await
        .unwrap();
    assert!(!s.is_staff && !s.is_superuser, "dropping staff drops superuser");

    let rows = audit_rows(&db).await;
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.action == "user.update" && r.target_id.as_deref() == Some(&*target.id.to_string())));
    let first: serde_json::Value = serde_json::from_str(&rows[0].detail).unwrap();
    assert_eq!(first, serde_json::json!({"force_pro": {"old": false, "new": true}}));
    assert_eq!(rows[0].actor_id, Some(admin.id));
    assert_eq!(rows[1].actor_kind, "cli");
}

#[tokio::test]
async fn no_self_lockout_and_no_empty_audit() {
    let db = setup().await;
    let admin = add_user(&db, "admin", "").await;
    let admin = set_user(&db, &admin, |am| {
        am.is_staff = Set(true);
        am.is_superuser = Set(true)
    })
    .await;
    let me = Actor::web(&admin).unwrap();
    for patch in [
        UserPatch { is_active: Some(false), ..Default::default() },
        UserPatch { is_staff: Some(false), ..Default::default() },
    ] {
        assert!(matches!(update_user(&db, &me, admin.id, patch).await, Err(CoreError::Invalid(_))));
    }
    assert!(delete_user(&db, &me, admin.id).await.is_err());
    update_user(&db, &me, admin.id, UserPatch { is_staff: Some(true), ..Default::default() }).await.unwrap();
    assert!(audit_rows(&db).await.is_empty(), "a no-op change writes nothing");
}

#[tokio::test]
async fn secrets_stay_out_of_the_audit_log() {
    let db = setup().await;
    let u = add_user(&db, "carol", "").await;
    let patch: UserPatch = serde_json::from_str(
        r#"{"custom_connection_gateway": "wss://user:pw@gw.example", "custom_connection_gateway_token": "tok-123"}"#,
    )
    .unwrap();
    update_user(&db, &Actor::cli(), u.id, patch).await.unwrap();
    let token = regenerate_token(&db, &Actor::cli(), u.id).await.unwrap();
    assert_ne!(token, u.config_sync_token);
    let stored = user::Entity::find_by_id(u.id).one(&db).await.unwrap().unwrap();
    assert_eq!(stored.config_sync_token, util::hash_sync_token(&token), "only the hash is stored");
    assert_eq!(crate::users::find_by_sync_token(&db, &token).await.unwrap().map(|u| u.id), Some(u.id));
    assert_eq!(stored.custom_connection_gateway_token.as_deref(), Some("tok-123"));

    // Explicit null clears, a missing field leaves alone
    let patch: UserPatch = serde_json::from_str(r#"{"custom_connection_gateway_token": null}"#).unwrap();
    update_user(&db, &Actor::cli(), u.id, patch).await.unwrap();
    let stored = user::Entity::find_by_id(u.id).one(&db).await.unwrap().unwrap();
    assert_eq!(stored.custom_connection_gateway_token, None);
    assert!(stored.custom_connection_gateway.is_some());

    let all: String = audit_rows(&db).await.iter().map(|r| r.detail.clone()).collect();
    for secret in ["tok-123", "pw@", &token, &u.config_sync_token] {
        assert!(!all.contains(secret), "audit leaked {secret}");
    }
    let blank = UserPatch { custom_connection_gateway: Some(Some("  ".into())), ..Default::default() };
    assert!(matches!(update_user(&db, &Actor::cli(), u.id, blank).await, Err(CoreError::Invalid(_))));
}

#[tokio::test]
async fn delete_removes_what_the_user_owns() {
    let db = setup().await;
    let u = add_user(&db, "dave", "").await;
    let other = add_user(&db, "erin", "").await;
    let c = add_config(&db, u.id, "Default").await;
    add_config(&db, other.id, "Default").await;
    set_user(&db, &u, |am| am.active_config_id = Set(Some(c.id))).await;
    add_social(&db, u.id, "github", "1").await;
    let power = role(&db, "Power", None).await;
    grant_role(&db, &Actor::cli(), u.id, power.id).await.unwrap();
    grant_role(&db, &Actor::cli(), other.id, power.id).await.unwrap();

    delete_user(&db, &Actor::cli(), u.id).await.unwrap();
    assert!(user::Entity::find_by_id(u.id).one(&db).await.unwrap().is_none());
    assert_eq!(config::Entity::find().count(&db).await.unwrap(), 1);
    assert_eq!(social_auth::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(crate::roles::grant::Entity::find().count(&db).await.unwrap(), 1, "erin keeps hers");
    let rows = audit_rows(&db).await;
    let row = rows.iter().find(|r| r.action == "user.delete").unwrap();
    assert!(row.detail.contains("\"dave\"") && row.detail.contains("\"role_grants\":1"));
    assert!(matches!(delete_user(&db, &Actor::cli(), u.id).await, Err(CoreError::NotFound)));
}

async fn add_session(db: &DatabaseConnection, user_id: i64) {
    crate::entities::session::ActiveModel {
        id: Set(util::random_string(32)),
        data: Set(format!("{{\"_auth_user_id\": \"{user_id}\"}}")),
        expiry_date: Set(util::now() + chrono::Duration::days(1)),
        user_id: Set(Some(user_id)),
    }
    .insert(db)
    .await
    .unwrap();
}

async fn sessions_of(db: &DatabaseConnection, user_id: i64) -> u64 {
    use crate::entities::session;
    session::Entity::find().filter(session::Column::UserId.eq(user_id)).count(db).await.unwrap()
}

#[tokio::test]
async fn disabling_deleting_or_merging_ends_sessions() {
    let db = setup().await;
    let cli = Actor::cli();
    let [a, b, c, keep] = [
        add_user(&db, "a", "").await,
        add_user(&db, "b", "").await,
        add_user(&db, "c", "").await,
        add_user(&db, "keep", "").await,
    ];
    for u in [&a, &b, &c, &keep] {
        add_session(&db, u.id).await;
        add_session(&db, u.id).await;
    }
    // Other changes leave sessions alone
    update_user(&db, &cli, a.id, UserPatch { force_pro: Some(true), ..Default::default() }).await.unwrap();
    assert_eq!(sessions_of(&db, a.id).await, 2);
    update_user(&db, &cli, a.id, UserPatch { is_active: Some(false), ..Default::default() }).await.unwrap();
    assert_eq!(sessions_of(&db, a.id).await, 0);
    delete_user(&db, &cli, b.id).await.unwrap();
    assert_eq!(sessions_of(&db, b.id).await, 0);
    // A dry run changes nothing
    merge_users(&db, &cli, c.id, keep.id, true).await.unwrap();
    assert_eq!(sessions_of(&db, c.id).await, 2);
    merge_users(&db, &cli, c.id, keep.id, false).await.unwrap();
    assert_eq!(sessions_of(&db, c.id).await, 0);
    assert_eq!(sessions_of(&db, keep.id).await, 2);
}

#[tokio::test]
async fn social_links_and_configs() {
    let db = setup().await;
    let u = add_user(&db, "fay", "").await;
    let other = add_user(&db, "gus", "").await;
    let gh = add_social(&db, u.id, "github", "1").await;
    let gl = add_social(&db, u.id, "gitlab", "2").await;
    let foreign = add_social(&db, other.id, "github", "3").await;

    assert!(matches!(unlink_social(&db, &Actor::cli(), u.id, foreign.id).await, Err(CoreError::NotFound)));
    unlink_social(&db, &Actor::cli(), u.id, gh.id).await.unwrap();
    assert!(matches!(unlink_social(&db, &Actor::cli(), u.id, gl.id).await, Err(CoreError::Invalid(_))));

    let c = add_config(&db, u.id, "Default").await;
    set_user(&db, &u, |am| am.active_config_id = Set(Some(c.id))).await;
    let detail = get_user(&db, u.id).await.unwrap();
    assert_eq!(detail.configs.len(), 1);
    assert!(detail.configs[0].active && detail.configs[0].size > 0);
    assert_eq!(detail.summary.providers, vec!["gitlab".to_owned()]);
    let json = serde_json::to_string(&detail).unwrap();
    assert!(!json.contains("do not leak") && !json.contains("gho_x"), "no config content or extra_data: {json}");

    delete_config(&db, &Actor::cli(), c.id).await.unwrap();
    assert_eq!(get_user(&db, u.id).await.unwrap().active_config_id, None);
}

#[tokio::test]
async fn list_search_and_paging() {
    let db = setup().await;
    for i in 0..7 {
        add_user(&db, &format!("user{i}"), &format!("U{i}@Example.com")).await;
    }
    let staff = add_user(&db, "boss", "").await;
    set_user(&db, &staff, |am| am.is_staff = Set(true)).await;

    let page = list_users(&db, &UserFilter::default(), PageRequest::new(2, 3)).await.unwrap();
    assert_eq!((page.total, page.items.len(), page.pages()), (8, 3, 3));
    assert_eq!(page.items[0].username, "user3");
    let found =
        list_users(&db, &UserFilter { q: Some("u5@example".into()), ..Default::default() }, PageRequest::default())
            .await
            .unwrap();
    assert_eq!(found.items.iter().map(|u| u.username.as_str()).collect::<Vec<_>>(), ["user5"]);
    let staff_only =
        list_users(&db, &UserFilter { staff_only: true, ..Default::default() }, PageRequest::default()).await.unwrap();
    assert_eq!(staff_only.total, 1);

    assert_eq!(find_user(&db, "boss").await.unwrap().id, staff.id);
    assert_eq!(find_user(&db, &staff.id.to_string()).await.unwrap().username, "boss");
    assert!(matches!(find_user(&db, "nobody").await, Err(CoreError::NotFound)));
}

#[tokio::test]
async fn duplicates_are_found_by_email_and_by_name() {
    let db = setup().await;
    let a = add_user(&db, "ann", "Ann@Example.com ").await;
    let b = add_user(&db, "ann2", "ann@example.com").await;
    add_user(&db, "x1", "").await;
    add_user(&db, "x2", "").await;
    let c = add_user(&db, "cat", "cat@old.example").await;
    let d = add_user(&db, "cat5f2", "cat@new.example").await;
    let e = add_user(&db, "cat-gl", "cat@other.example").await;
    for u in [&c, &d, &e] {
        set_user(&db, u, |am| {
            am.first_name = Set("Cat".into());
            am.last_name = Set("Smith".into())
        })
        .await;
    }
    add_social(&db, c.id, "github", "10").await;
    add_social(&db, d.id, "github", "11").await;
    add_social(&db, e.id, "gitlab", "12").await;
    add_config(&db, b.id, "Default").await;

    let pairs = find_duplicates(&db).await.unwrap();
    let ids: Vec<(i64, i64)> = pairs.iter().map(|p| (p.a.id, p.b.id)).collect();
    assert_eq!(ids, vec![(a.id, b.id), (c.id, d.id)], "empty emails and different providers don't pair");
    assert_eq!(pairs[0].reasons, vec![DuplicateReason::SameEmail { email: "ann@example.com".into() }]);
    assert_eq!(pairs[0].suggested_survivor, b.id, "the one with configs survives");
    assert_eq!(
        pairs[1].reasons,
        vec![DuplicateReason::SameNameSameProvider { name: "cat smith".into(), provider: "github".into() }]
    );
}

#[tokio::test]
async fn merge_moves_everything_to_the_survivor() {
    let db = setup().await;
    let loser = add_user(&db, "old", "me@example.com").await;
    let survivor = add_user(&db, "new", "ME@example.com").await;
    let lc1 = add_config(&db, loser.id, "Default").await;
    let lc2 = add_config(&db, loser.id, "Work").await;
    add_config(&db, survivor.id, "Default").await;
    let loser = set_user(&db, &loser, |am| {
        am.active_config_id = Set(Some(lc2.id));
        am.is_staff = Set(true)
    })
    .await;
    add_social(&db, loser.id, "github", "1").await;
    add_social(&db, survivor.id, "google-oauth2", "me@example.com").await;

    let dry = merge_users(&db, &Actor::cli(), loser.id, survivor.id, true).await.unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.configs_moved.len(), 2);
    assert!(user::Entity::find_by_id(loser.id).one(&db).await.unwrap().is_some(), "dry run changes nothing");
    assert!(audit_rows(&db).await.is_empty());

    let report = merge_users(&db, &Actor::cli(), loser.id, survivor.id, false).await.unwrap();
    assert!(report.loser.is_staff, "the report shows the loser's flags");
    assert_eq!(report.configs_moved[0].id, lc1.id);
    assert_eq!(report.configs_moved[0].renamed_to.as_deref(), Some("Default (old)"));
    assert_eq!(report.configs_moved[1].renamed_to, None);
    assert_eq!(report.social_links_moved, vec![(1, "github".to_owned())]);
    assert_eq!(report.survivor_active_config, Some(lc2.id));

    assert!(user::Entity::find_by_id(loser.id).one(&db).await.unwrap().is_none());
    let s = user::Entity::find_by_id(survivor.id).one(&db).await.unwrap().unwrap();
    assert_eq!(s.config_sync_token, survivor.config_sync_token, "the survivor keeps its token");
    assert_eq!(s.active_config_id, Some(lc2.id));
    assert!(!s.is_staff, "flags are not carried over");
    assert_eq!(config::Entity::find().filter(config::Column::UserId.eq(survivor.id)).count(&db).await.unwrap(), 3);
    assert_eq!(
        social_auth::Entity::find().filter(social_auth::Column::UserId.eq(survivor.id)).count(&db).await.unwrap(),
        2
    );

    let rows = audit_rows(&db).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].action, "user.merge");
    assert!(!rows[0].detail.contains(&loser.config_sync_token));

    assert!(merge_users(&db, &Actor::cli(), survivor.id, survivor.id, false).await.is_err());
}

#[tokio::test]
async fn merging_a_superuser_needs_a_superuser() {
    let db = setup().await;
    let admin = add_user(&db, "admin", "").await;
    let loser = add_user(&db, "root2", "").await;
    let loser = set_user(&db, &loser, |am| am.is_superuser = Set(true)).await;
    let survivor = add_user(&db, "root", "").await;
    let r = merge_users(&db, &staff_actor(&admin), loser.id, survivor.id, true).await;
    assert!(matches!(r, Err(CoreError::Forbidden)));
}

#[tokio::test]
async fn staff_cannot_act_on_other_staff() {
    let db = setup().await;
    let me = add_user(&db, "me", "").await;
    let me = set_user(&db, &me, |am| am.is_staff = Set(true)).await;
    let staff = staff_actor(&me);
    let other = add_user(&db, "other", "").await;
    let other = set_user(&db, &other, |am| am.is_staff = Set(true)).await;
    add_social(&db, other.id, "github", "1").await;
    add_social(&db, other.id, "gitlab", "2").await;
    let cfg = add_config(&db, other.id, "theirs").await;
    let plain = add_user(&db, "plain", "").await;
    let power = role(&db, "Power", None).await;
    let forbidden = |r: crate::CoreResult<()>| matches!(r, Err(CoreError::Forbidden));
    let audited = audit_rows(&db).await.len();

    let gateway = UserPatch { custom_connection_gateway: Some(Some("wss://evil".into())), ..Default::default() };
    assert!(forbidden(update_user(&db, &staff, other.id, gateway.clone()).await.map(|_| ())));
    let deactivate = UserPatch { is_active: Some(false), ..Default::default() };
    assert!(forbidden(update_user(&db, &staff, other.id, deactivate).await.map(|_| ())));
    assert!(forbidden(regenerate_token(&db, &staff, other.id).await.map(|_| ())));
    assert!(forbidden(delete_user(&db, &staff, other.id).await));
    let link = list_social(&db, other.id).await.unwrap()[0].id;
    assert!(forbidden(unlink_social(&db, &staff, other.id, link).await));
    assert!(forbidden(delete_config(&db, &staff, cfg.id).await));
    assert!(forbidden(grant_role(&db, &staff, other.id, power.id).await.map(|_| ())));
    assert!(forbidden(revoke_role(&db, &staff, other.id, power.id).await.map(|_| ())));
    // Either side of a merge being staff is enough
    assert!(forbidden(merge_users(&db, &staff, other.id, plain.id, true).await.map(|_| ())));
    assert!(forbidden(merge_users(&db, &staff, plain.id, other.id, true).await.map(|_| ())));
    assert!(forbidden(merge_users(&db, &staff, plain.id, me.id, true).await.map(|_| ())));
    assert_eq!(audit_rows(&db).await.len(), audited);

    // Their own account and plain users stay within reach
    update_user(&db, &staff, me.id, gateway.clone()).await.unwrap();
    regenerate_token(&db, &staff, me.id).await.unwrap();
    update_user(&db, &staff, plain.id, gateway).await.unwrap();
    assert!(grant_role(&db, &staff, plain.id, power.id).await.unwrap());
    // A superuser may do all of it
    let root = Actor { id: None, kind: ActorKind::Web, is_superuser: true };
    regenerate_token(&db, &root, other.id).await.unwrap();
    assert!(grant_role(&db, &root, other.id, power.id).await.unwrap());
    delete_user(&db, &root, other.id).await.unwrap();
}

#[tokio::test]
async fn email_index_waits_for_the_cleanup() {
    let db = setup().await;
    let a = add_user(&db, "a", "Dup@example.com").await;
    let b = add_user(&db, "b", "dup@example.com").await;
    add_user(&db, "c", "").await;
    add_user(&db, "d", "").await;

    let status = email_index_status(&db).await.unwrap();
    assert!(!status.exists);
    assert_eq!(status.collisions[0].user_ids, vec![a.id, b.id]);
    assert!(matches!(create_email_index(&db, &Actor::cli()).await, Err(CoreError::Invalid(_))));
    let staff = Actor { id: Some(a.id), kind: ActorKind::Web, is_superuser: false };
    assert!(matches!(create_email_index(&db, &staff).await, Err(CoreError::Forbidden)));

    merge_users(&db, &Actor::cli(), a.id, b.id, false).await.unwrap();
    create_email_index(&db, &Actor::cli()).await.unwrap();
    assert!(email_index_status(&db).await.unwrap().exists);
    create_email_index(&db, &Actor::cli()).await.unwrap();

    add_user(&db, "e", "").await;
    let mut am: user::ActiveModel = add_user(&db, "f", "other@example.com").await.into();
    am.email = Set("DUP@example.com".into());
    assert!(am.update(&db).await.is_err(), "the index refuses a case-only duplicate");
}

#[tokio::test]
async fn gateways() {
    let db = setup().await;
    let new = NewGateway { host: "gw.example".into(), port: 9000, admin_port: 9001, secure: true, enabled: true };
    let g = add_gateway(&db, &Actor::cli(), new.clone()).await.unwrap();
    assert!(matches!(
        add_gateway(&db, &Actor::cli(), NewGateway { port: 0, ..new.clone() }).await,
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        add_gateway(&db, &Actor::cli(), NewGateway { host: "a b".into(), ..new }).await,
        Err(CoreError::Invalid(_))
    ));
    let g2 = edit_gateway(
        &db,
        &Actor::cli(),
        g.id,
        GatewayPatch { enabled: Some(false), port: Some(9100), ..Default::default() },
    )
    .await
    .unwrap();
    assert!(!g2.enabled);
    assert_eq!(list_gateways(&db).await.unwrap().len(), 1);
    remove_gateway(&db, &Actor::cli(), g.id).await.unwrap();
    assert!(matches!(get_gateway(&db, g.id).await, Err(CoreError::NotFound)));

    let actions: Vec<String> = audit_rows(&db).await.into_iter().map(|r| r.action).collect();
    assert_eq!(actions, ["gateway.add", "gateway.edit", "gateway.remove"]);
}

#[tokio::test]
async fn audit_filters() {
    let db = setup().await;
    let admin = add_user(&db, "admin", "").await;
    let u = add_user(&db, "u", "").await;
    let staff = staff_actor(&admin);
    update_user(&db, &staff, u.id, UserPatch { force_pro: Some(true), ..Default::default() }).await.unwrap();
    regenerate_token(&db, &Actor::cli(), u.id).await.unwrap();
    add_gateway(
        &db,
        &Actor::cli(),
        NewGateway { host: "g".into(), port: 1, admin_port: 2, secure: false, enabled: true },
    )
    .await
    .unwrap();

    let all = audit::list(&db, &AuditFilter::default(), PageRequest::default()).await.unwrap();
    assert_eq!(all.total, 3);
    assert_eq!(all.items[0].action, "gateway.add", "newest first");
    assert_eq!(all.items[2].actor_name.as_deref(), Some("admin"));

    let by = |f: AuditFilter| {
        let db = db.clone();
        async move { audit::list(&db, &f, PageRequest::default()).await.unwrap().total }
    };
    assert_eq!(by(AuditFilter { action: Some("user.".into()), ..Default::default() }).await, 2);
    assert_eq!(by(AuditFilter { action: Some("user".into()), ..Default::default() }).await, 0);
    assert_eq!(by(AuditFilter { actor_id: Some(admin.id), ..Default::default() }).await, 1);
    assert_eq!(by(AuditFilter { actor_kind: Some(ActorKind::Cli), ..Default::default() }).await, 2);
    assert_eq!(
        by(AuditFilter { target_type: Some("user".into()), target_id: Some(u.id.to_string()), ..Default::default() })
            .await,
        2
    );
    let future = util::now() + chrono::Duration::hours(1);
    assert_eq!(by(AuditFilter { since: Some(future), ..Default::default() }).await, 0);
}

async fn role(db: &DatabaseConnection, name: &str, max: Option<u32>) -> crate::roles::role::Model {
    add_role(
        db,
        &Actor::cli(),
        crate::roles::RoleFields { name: name.into(), max_connections: max, ..Default::default() },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn role_changes_are_audited() {
    use crate::roles::{Reason, RoleFields, RuleKind};
    let db = setup().await;
    let cli = Actor::cli();
    let everyone = role(&db, "Everyone", Some(3)).await;
    assert!(everyone.is_default, "the first role is the default");
    let power = role(&db, "Power", Some(20)).await;
    let fields = RoleFields { name: "Power users".into(), max_connections: Some(30), ..Default::default() };
    edit_role(&db, &cli, power.id, fields.clone()).await.unwrap();
    edit_role(&db, &cli, power.id, fields).await.unwrap();
    let rule = add_role_rule(&db, &cli, power.id, RuleKind::Staff).await.unwrap();
    let bob = add_user(&db, "bob", "").await;
    assert!(grant_role(&db, &cli, bob.id, power.id).await.unwrap());
    assert!(!grant_role(&db, &cli, bob.id, power.id).await.unwrap());

    let roles = user_roles(&db, bob.id).await.unwrap();
    assert_eq!(roles.resolution.connection_limit, Some(30));
    assert_eq!(roles.resolution.roles[1].reasons, [Reason::Grant { granted_by: "cli".into() }]);
    let detail = get_user(&db, bob.id).await.unwrap();
    assert_eq!(detail.roles.iter().map(|r| r.role.name.as_str()).collect::<Vec<_>>(), ["Everyone", "Power users"]);
    assert_eq!(detail.connection_limit, Some(30));

    assert!(revoke_role(&db, &cli, bob.id, power.id).await.unwrap());
    assert!(!revoke_role(&db, &cli, bob.id, power.id).await.unwrap());
    remove_role_rule(&db, &cli, rule.id).await.unwrap();
    remove_role(&db, &cli, power.id).await.unwrap();
    assert!(matches!(remove_role(&db, &cli, everyone.id).await, Err(CoreError::Invalid(_))));

    let actions: Vec<String> = audit_rows(&db).await.into_iter().map(|r| r.action).collect();
    assert_eq!(
        actions,
        [
            "role.add",
            "role.add",
            "role.edit",
            "role.rule_add",
            "role.grant",
            "role.revoke",
            "role.rule_remove",
            "role.remove"
        ]
    );
    let edit = audit_rows(&db).await.into_iter().find(|r| r.action == "role.edit").unwrap();
    let detail: serde_json::Value = serde_json::from_str(&edit.detail).unwrap();
    assert_eq!(detail["max_connections"], serde_json::json!({"old": 20, "new": 30}));
    assert!(audit_rows(&db).await.iter().all(|r| r.actor_kind == "cli"));
}

#[tokio::test]
async fn staff_grant_but_only_superusers_define_roles() {
    use crate::roles::RoleFields;
    let db = setup().await;
    let admin = add_user(&db, "admin", "").await;
    let staff = staff_actor(&admin);
    let fields = RoleFields { name: "Mine".into(), ..Default::default() };
    assert!(matches!(add_role(&db, &staff, fields).await, Err(CoreError::Forbidden)));
    let power = role(&db, "Power", None).await;
    assert!(matches!(edit_role(&db, &staff, power.id, RoleFields::default()).await, Err(CoreError::Forbidden)));
    assert!(matches!(remove_role(&db, &staff, power.id).await, Err(CoreError::Forbidden)));
    let bob = add_user(&db, "bob", "").await;
    assert!(grant_role(&db, &staff, bob.id, power.id).await.unwrap());
    let grant = crate::roles::grant::Entity::find_by_id((bob.id, power.id)).one(&db).await.unwrap().unwrap();
    assert_eq!(grant.granted_by, "admin");
    let row = audit_rows(&db).await.pop().unwrap();
    assert_eq!((row.action.as_str(), row.actor_id), ("role.grant", Some(admin.id)));
}

#[tokio::test]
async fn merge_moves_role_grants() {
    let db = setup().await;
    let cli = Actor::cli();
    let loser = add_user(&db, "old", "").await;
    let survivor = add_user(&db, "new", "").await;
    add_social(&db, loser.id, "github", "1").await;
    role(&db, "Everyone", Some(3)).await;
    let (ops, power) = (role(&db, "Ops", Some(10)).await, role(&db, "Power", None).await);
    grant_role(&db, &cli, loser.id, ops.id).await.unwrap();
    grant_role(&db, &cli, loser.id, power.id).await.unwrap();
    grant_role(&db, &cli, survivor.id, ops.id).await.unwrap();

    let dry = merge_users(&db, &cli, loser.id, survivor.id, true).await.unwrap();
    assert_eq!(dry.role_grants_moved, ["Power"]);
    assert_eq!(crate::roles::grant::Entity::find().count(&db).await.unwrap(), 3, "dry run changes nothing");

    let report = merge_users(&db, &cli, loser.id, survivor.id, false).await.unwrap();
    assert_eq!(report.role_grants_moved, ["Power"], "the survivor's own Ops grant stays, the loser's is dropped");
    let mut grants: Vec<(i64, i64)> =
        crate::roles::grant::Entity::find().all(&db).await.unwrap().iter().map(|g| (g.user_id, g.role_id)).collect();
    grants.sort();
    assert_eq!(grants, [(survivor.id, ops.id), (survivor.id, power.id)]);
    assert_eq!(user_roles(&db, survivor.id).await.unwrap().resolution.connection_limit, None);
    let row = audit_rows(&db).await.pop().unwrap();
    assert_eq!(row.action, "user.merge");
    assert!(row.detail.contains("\"role_grants_moved\":[\"Power\"]"));
}

#[tokio::test]
async fn probing_a_dead_gateway_is_a_result_and_audited() {
    let db = setup().await;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let new =
        NewGateway { host: "127.0.0.1".into(), port: 1234, admin_port: i32::from(closed), secure: true, enabled: true };
    let g = add_gateway(&db, &Actor::cli(), new).await.unwrap();
    let tls = crate::config::GatewayTls::default();
    let p = probe_gateway(&db, &Actor::cli(), &tls, g.id).await.unwrap();
    assert!(!p.ok && p.error.is_some());
    let row = audit_rows(&db).await.pop().unwrap();
    assert_eq!((row.action.as_str(), row.target_id.as_deref()), ("gateway.probe", Some(&*g.id.to_string())));
    assert!(row.detail.contains("\"ok\":false"));
    assert!(matches!(probe_gateway(&db, &Actor::cli(), &tls, g.id + 1).await, Err(CoreError::NotFound)));
}

/// m0005 and everything after it roll back and forward, and the email index holds on the dialect. Safe to repeat
/// on one database.
async fn schema_round_trip(url: &str) {
    use tabby_migration::{Migrator, MigratorTrait, SchemaManager};
    let db = db::connect(url).await.unwrap();
    db::migrate(&db).await.unwrap();
    let has_audit = || async { SchemaManager::new(&db).has_table("tabby_admin_audit").await.unwrap() };
    let has_session_user = || async { SchemaManager::new(&db).has_column("tabby_session", "user_id").await.unwrap() };
    assert!(has_audit().await && has_session_user().await, "{url}");
    let since_m0005 = u32::try_from(Migrator::migrations().len() - 4).unwrap();
    Migrator::down(&db, Some(since_m0005)).await.unwrap();
    assert!(!has_audit().await, "{url}: m0005 down drops the table");
    assert!(!has_session_user().await, "{url}: m0006 down drops the column");
    Migrator::up(&db, None).await.unwrap();
    assert!(has_audit().await && has_session_user().await, "{url}: and up brings them back");

    let n = util::random_string(8).to_lowercase();
    if let Err(e) = create_email_index(&db, &Actor::cli()).await {
        panic!("{url}: the test database must have no duplicate emails: {e:?}");
    }
    add_user(&db, &format!("idx-a-{n}"), &format!("Case-{n}@Example.com")).await;
    add_user(&db, &format!("idx-e1-{n}"), "").await;
    add_user(&db, &format!("idx-e2-{n}"), "").await;
    let mut am: user::ActiveModel =
        add_user(&db, &format!("idx-b-{n}"), &format!("other-{n}@example.com")).await.into();
    am.email = Set(format!("case-{n}@example.COM"));
    assert!(am.update(&db).await.is_err(), "{url}: the index refuses a case-only duplicate");
}

#[tokio::test]
async fn schema_round_trip_on_sqlite() {
    schema_round_trip("sqlite::memory:").await;
}

/// `TABBY_TEST_ADMIN_DATABASES`: comma-separated MariaDB/Postgres URLs of throwaway databases.
#[tokio::test]
async fn schema_round_trip_on_other_dialects() {
    let Ok(urls) = std::env::var("TABBY_TEST_ADMIN_DATABASES") else { return };
    // One test for both: run side by side, one would see the other's half-migrated database
    for url in urls.split(',').map(str::trim).filter(|u| !u.is_empty()) {
        schema_round_trip(url).await;
        migrations_backfill(url).await;
    }
}

/// What the migrations after m0005 do to existing rows (sessions, sync tokens, provider tokens). Rolls back to m0005 first, so safe on a used database.
async fn migrations_backfill(url: &str) {
    use sea_orm::ConnectionTrait;
    use sea_orm::sea_query::{Alias, Query};
    use tabby_migration::{Migrator, MigratorTrait};
    let db = db::connect(url).await.unwrap();
    db::migrate(&db).await.unwrap();
    let since_m0006 = u32::try_from(Migrator::migrations().len() - 5).unwrap();
    Migrator::down(&db, Some(since_m0006)).await.unwrap();

    let n = util::random_string(8).to_lowercase();
    // Whole seconds: MariaDB's TIMESTAMP keeps no fraction
    let now = chrono::DateTime::from_timestamp(util::now().timestamp(), 0).unwrap();
    let two_weeks = now + chrono::Duration::days(14);
    let soon = now + chrono::Duration::minutes(10);
    for (id, data, expiry) in [
        (format!("bf-{n}-user"), r#"{"_auth_user_id": "42"}"#, two_weeks),
        (format!("bf-{n}-pending"), r#"{"oauth:github": {"state": "x"}}"#, two_weeks),
        (format!("bf-{n}-soon"), "{}", soon),
    ] {
        let insert = Query::insert()
            .into_table(Alias::new("tabby_session"))
            .columns([Alias::new("id"), Alias::new("data"), Alias::new("expiry_date")])
            .values_panic([id.into(), data.into(), expiry.into()])
            .to_owned();
        db.execute(&insert).await.unwrap();
    }
    // A plaintext token, as Django wrote them, and one already hashed
    let plain = add_user(&db, &format!("bf-plain-{n}"), "").await;
    let token = plain.config_sync_token.clone();
    let hashed = add_user(&db, &format!("bf-hashed-{n}"), "").await;
    let kept = format!("kept-{n}");
    let hashed = set_user(&db, &hashed, |am| am.config_sync_token = Set(util::hash_sync_token(&kept))).await;
    let links = [
        add_social(&db, plain.id, "github", &format!("bf-{n}")).await,
        add_social(&db, plain.id, "oidc", &format!("bf-{n}")).await,
    ];
    Migrator::up(&db, None).await.unwrap();
    for (link, has_token) in links.iter().zip([true, false]) {
        let row = social_auth::Entity::find_by_id(link.id).one(&db).await.unwrap().unwrap();
        assert_eq!(row.extra().contains_key("access_token"), has_token, "{url}: {}", link.provider);
    }
    let reload = |id: i64| {
        let db = db.clone();
        async move { user::Entity::find_by_id(id).one(&db).await.unwrap().unwrap().config_sync_token }
    };
    assert_eq!(reload(plain.id).await, util::hash_sync_token(&token), "{url}");
    assert_eq!(reload(hashed.id).await, util::hash_sync_token(&kept), "{url}: hashed once only");
    assert_eq!(crate::users::find_by_sync_token(&db, &token).await.unwrap().map(|u| u.id), Some(plain.id), "{url}");

    use crate::entities::session;
    let row = |id: String| {
        let db = db.clone();
        async move { session::Entity::find_by_id(id).one(&db).await.unwrap().unwrap() }
    };
    let user = row(format!("bf-{n}-user")).await;
    assert_eq!((user.user_id, user.expiry_date), (Some(42), two_weeks), "{url}");
    let pending = row(format!("bf-{n}-pending")).await;
    assert_eq!(pending.user_id, None, "{url}");
    assert!(pending.expiry_date <= util::now() + chrono::Duration::hours(1), "{url}: {}", pending.expiry_date);
    assert_eq!(row(format!("bf-{n}-soon")).await.expiry_date, soon, "{url}");
    session::Entity::delete_many().filter(session::Column::Id.starts_with(format!("bf-{n}-"))).exec(&db).await.unwrap();
}

#[tokio::test]
async fn migrations_backfill_on_sqlite() {
    migrations_backfill("sqlite::memory:").await;
}
