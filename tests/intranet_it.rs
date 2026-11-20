//! A company intranet (FERRUM-ECOSYSTEM-001) against a real PostgreSQL
//! (`FERRUM_INTRANET_TEST_DATABASE_URL`, default `postgres://ferrum:ferrum@localhost:5432/ferrum_intranet_test`;
//! reset first): spaces open to everyone or to their members, with links that are never scripts;
//! announcements published to everyone, or to a members-only space's members alone, who are told
//! in the app; acknowledged once each; kept as posted once published; archived by hand or after
//! they expire; and who may do what.

use chrono::Duration;
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, Error, HookRegistry, Kernel, KernelSettings, ListQuery};
use ferrum_meta::Catalog;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

fn obj(v: Value) -> Doc {
    v.as_object().cloned().unwrap()
}

fn uid(v: &Value) -> Uuid {
    v.as_str().unwrap_or_else(|| panic!("not an id: {v}")).parse().unwrap()
}

struct T {
    k: Arc<Kernel>,
    slug: String,
    tenant: Uuid,
    admin: Ctx,
}

impl T {
    async fn insert(&self, ctx: &Ctx, entity: &str, v: Value) -> Doc {
        self.k.insert(ctx, entity, obj(v)).await.unwrap_or_else(|e| panic!("insert {entity}: {e:?}"))
    }
    async fn get(&self, entity: &str, id: Uuid) -> Doc {
        self.k.get(&self.admin, entity, id, false).await.unwrap_or_else(|e| panic!("get {entity}: {e:?}"))
    }
    async fn user(&self, email: &str, roles: &[&str]) -> Ctx {
        let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
        let id = self.k.create_user(&self.admin, email, email, Some("Correct-Horse-9"), &roles, false).await.expect("user");
        let s = self.k.login(&self.slug, email, "Correct-Horse-9").await.expect("login");
        self.k.load_ctx(self.tenant, id, Some(s.token_version), "it".into()).await.expect("ctx")
    }
    async fn act(&self, ctx: &Ctx, id: Uuid, action: &str) -> Result<Value, Error> {
        self.k.run_action(ctx, "Announcement", id, action, Value::Null).await
    }
    /// The announcements `ctx` may list.
    async fn seen(&self, ctx: &Ctx) -> Vec<String> {
        let rows = self.k.list(ctx, "Announcement", &ListQuery::default()).await.expect("list").rows;
        let mut titles: Vec<String> = rows.iter().filter_map(|r| r.get("title").and_then(Value::as_str).map(str::to_string)).collect();
        titles.sort();
        titles
    }
    async fn told(&self, user: Uuid) -> i64 {
        let mut tx = self.k.db.tenant_tx(self.tenant).await.unwrap();
        let n: i64 = sqlx::query_scalar("select count(*) from notification where tenant_id = $1 and user_id = $2 and kind = 'intranet.announcement'")
            .bind(self.tenant)
            .bind(user)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        n
    }
}

fn refused<V: std::fmt::Debug>(r: Result<V, Error>, kind: &str, says: &str) {
    let msg = format!("{r:?}");
    let ok = matches!(
        (&r, kind),
        (Err(Error::Invalid(_) | Error::Validation(_)), "invalid") | (Err(Error::Forbidden(_)), "forbidden") | (Err(Error::NotFound(_)), "not found")
    );
    assert!(ok && msg.contains(says), "expected {kind} saying {says:?}, got {msg}");
}

/// One test at a time: each resets the database it runs against.
static DB: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn run<F: std::future::Future<Output = ()> + Send + 'static>(f: F) {
    let _one = DB.lock().unwrap_or_else(|e| e.into_inner());
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(f).await.unwrap() });
}

#[test]
fn a_company_intranet() {
    run(scenario());
}

/// A reset database with the platform, Intranet and one workspace `slug` whose administrator is admin@acme.test.
async fn boot(slug: &str) -> T {
    let url = std::env::var("FERRUM_INTRANET_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_intranet_test".into());
    let db = Db::connect(DbConfig { url, max_connections: 16, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists public cascade; create schema public;").execute(&db.pool).await.expect("reset");
    let mut packages = ferrum_domain::packages().expect("platform packages");
    packages.extend(ferrum_app_intranet::packages().expect("app packages"));
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    ferrum_app_intranet::register(&mut hooks);
    let settings = KernelSettings::default();
    let k = Kernel::boot(db, catalog, hooks, settings, None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let tenant = k
        .create_tenant(NewTenant {
            slug: slug.into(),
            name: "Acme".into(),
            admin_email: "admin@acme.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: vec!["intranet".into()],
            settings: Some(json!({"timezone": "UTC"})),
        })
        .await
        .expect("tenant");
    let session = k.login(slug, "admin@acme.test", "Correct-Horse-9").await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    T { k: k.clone(), slug: slug.into(), tenant, admin }
}

async fn scenario() {
    let t = boot("acme").await;
    let k = t.k.clone();
    let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
    let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
    let ben = t.user("ben@acme.test", &["Intranet Member"]).await;

    // ───────────── spaces ─────────────
    let script = t.k.insert(&editor, "IntranetSpace", obj(json!({"space_name": "Bad", "links": [{"label": "Click", "url": "javascript:alert(1)"}]}))).await;
    refused(script, "invalid", "must be a web address");
    let folder = t.k.insert(&editor, "IntranetSpace", obj(json!({"space_name": "Bad", "pages_folder": "not-an-id"}))).await;
    refused(folder, "invalid", "Drive folder");
    let company = t
        .insert(&editor, "IntranetSpace", json!({"space_name": "Company", "links": [{"label": "Handbook", "url": "https://handbook.acme.test"}, {"label": "Policies", "url": "/docs/f/policies"}]}))
        .await;
    assert_eq!(company["owner"], "comms@acme.test", "whoever made it keeps it");
    let eng = t
        .insert(
            &editor,
            "IntranetSpace",
            json!({"space_name": "Engineering", "visibility": "Members", "owner": "Lead@Acme.test",
                   "members": [{"user_email": "Ana@acme.test"}, {"user_email": "ana@acme.test", "member_role": "Editor"}]}),
        )
        .await;
    assert_eq!((eng["owner"].clone(), eng["members"].as_array().unwrap().len()), (json!("lead@acme.test"), 1), "kept once each, in lower case");
    let eng_id = uid(&eng["id"]);
    assert!(t.k.get(&ana, "IntranetSpace", eng_id, false).await.is_ok(), "a member sees a members-only space");
    refused(t.k.get(&ben, "IntranetSpace", eng_id, false).await, "not found", "");
    assert!(t.k.get(&ben, "IntranetSpace", uid(&company["id"]), false).await.is_ok(), "everyone sees an open space");
    refused(t.k.insert(&ana, "IntranetSpace", obj(json!({"space_name": "Mine"}))).await, "forbidden", "");

    // ───────────── announcements ─────────────
    let news = |title: &str, space: Option<Uuid>, ack: bool| json!({"title": title, "body": "**Read me**", "space": space.map(|s| s.to_string()), "needs_acknowledgement": ack});
    let all = uid(&t.insert(&editor, "Announcement", news("Office closed Friday", None, true)).await["id"]);
    let team = uid(&t.insert(&editor, "Announcement", news("Release freeze", Some(eng_id), false)).await["id"]);
    assert!(t.seen(&ana).await.is_empty() && t.seen(&ben).await.is_empty(), "drafts are the editors'");
    refused(t.act(&ana, all, "publish").await, "forbidden", "");
    let published = t.act(&editor, all, "publish").await.expect("published");
    assert_eq!((published["audience"].clone(), published["told"].clone()), (json!("Everyone"), json!(4)), "everyone is told");
    let to_team = t.act(&editor, team, "publish").await.expect("published to the team");
    assert_eq!((to_team["audience"].clone(), to_team["recipients"].clone()), (json!("Space members"), json!(2)), "its owner and members");
    assert_eq!(t.seen(&ana).await, ["Office closed Friday", "Release freeze"]);
    assert_eq!(t.seen(&ben).await, ["Office closed Friday"], "a members-only space's news is its members' alone");
    refused(t.k.get(&ben, "Announcement", team, false).await, "not found", "");
    assert_eq!((t.told(ana.user).await, t.told(ben.user).await), (2, 1));
    refused(t.act(&editor, all, "publish").await, "invalid", "is not available for this document");

    // Kept as posted: the words do not change, whether it is pinned does.
    let k2 = t.k.update(&editor, "Announcement", all, obj(json!({"body": "Open after all"})), None).await;
    refused(k2, "invalid", "stays as it was posted");
    t.k.update(&editor, "Announcement", all, obj(json!({"pinned": true})), None).await.expect("pinned");

    // Acknowledged once each, by those it asks.
    let first = t.act(&ana, all, "acknowledge").await.expect("acknowledged");
    assert_eq!(first["already"], json!(false));
    assert_eq!(t.act(&ana, all, "acknowledge").await.expect("again")["already"], json!(true));
    t.act(&ben, all, "acknowledge").await.expect("acknowledged");
    let acks = t.get("Announcement", all).await["acknowledgements"].as_array().unwrap().iter().map(|a| a["user_email"].clone()).collect::<Vec<_>>();
    assert_eq!(acks, [json!("ana@acme.test"), json!("ben@acme.test")]);
    refused(t.act(&ana, team, "acknowledge").await, "invalid", "is not available for this document");
    refused(t.act(&ben, team, "acknowledge").await, "not found", "");

    // Archived by hand, or once its last day has passed.
    t.act(&editor, team, "archive").await.expect("archived");
    assert_eq!(t.seen(&ana).await, ["Office closed Friday"], "archived news leaves the feed");
    let today = chrono::Utc::now().date_naive();
    t.k.update(&editor, "Announcement", all, obj(json!({"expires_on": (today - Duration::days(1)).to_string()})), None).await.expect("expires");
    ferrum_app_intranet::maintenance(&k, t.tenant).await.expect("upkeep");
    assert_eq!(t.get("Announcement", all).await["status"], "Archived");
    assert!(t.seen(&ben).await.is_empty());
}

// ───────────────────────────── personal data, notifications, search, the gate ─────────────────────────────

const KIND: &str = "intranet.announcement";

fn id_of(doc: &Doc) -> Uuid {
    uid(&doc["id"])
}

/// The notifications of the announcement kind `user` holds: (title, delivery).
async fn notices(t: &T, user: Uuid) -> Vec<(String, String)> {
    let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
    let rows: Vec<(String, String)> =
        sqlx::query_as("select title, delivery from notification where tenant_id = $1 and user_id = $2 and kind = $3 order by id")
            .bind(t.tenant)
            .bind(user)
            .bind(KIND)
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    rows
}

#[test]
fn an_erasure_reaches_every_address_but_the_proof_of_reading() {
    run(async {
        let t = boot("forget").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let lead = t.user("lead@acme.test", &["Intranet Editor"]).await;
        let _dev = t.user("dev@acme.test", &["Intranet Member"]).await;
        // The leaver owns a space, is a member of another, publishes an announcement to a members-only space (so is a
        // recipient of it), and acknowledges the company's notice.
        let eng =
            t.insert(&lead, "IntranetSpace", json!({"space_name": "Engineering", "visibility": "Members", "members": [{"user_email": "dev@acme.test"}]})).await;
        let ops = t
            .insert(&editor, "IntranetSpace", json!({"space_name": "Operations", "visibility": "Members", "members": [{"user_email": "lead@acme.test"}]}))
            .await;
        let release = t.insert(&lead, "Announcement", json!({"title": "Release freeze", "body": "No deploys", "space": eng["id"]})).await;
        t.act(&lead, id_of(&release), "publish").await.expect("published by the leaver");
        let ops_news = t.insert(&editor, "Announcement", json!({"title": "Ops rota", "body": "New rota", "space": ops["id"]})).await;
        t.act(&editor, id_of(&ops_news), "publish").await.expect("published to the leaver's space");
        let policy = t.insert(&editor, "Announcement", json!({"title": "Policy", "body": "Read it", "needs_acknowledgement": true})).await;
        t.act(&editor, id_of(&policy), "publish").await.expect("published");
        t.act(&lead, id_of(&policy), "acknowledge").await.expect("acknowledged");

        // Every table the app keeps that names the address, and where it is.
        let found = |email: &'static str| {
            let t = &t;
            async move {
                let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
                let tables: Vec<String> = sqlx::query_scalar(
                    "select tablename::text from pg_tables where schemaname = 'public' and tablename like 'e\\_%' \
                     and (tablename like '%announcement%' or tablename like '%intranet%' or tablename like '%space%')",
                )
                .fetch_all(&mut *tx)
                .await
                .unwrap();
                assert!(tables.len() >= 5, "the five tables are scanned: {tables:?}");
                let mut hits = vec![];
                for table in tables {
                    let n: i64 =
                        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select count(*) from {table} x where tenant_id = $1 and x::text ilike '%{email}%'")))
                            .bind(t.tenant)
                            .fetch_one(&mut *tx)
                            .await
                            .unwrap();
                    if n > 0 {
                        hits.push(table);
                    }
                }
                hits.sort();
                hits
            }
        };
        let before = found("lead@acme.test").await;
        assert!(before.len() >= 5, "the address is in all five places: {before:?}");
        let answer = t.k.erase_personal_data(&t.admin, "lead@acme.test", "his request").await.expect("erasure");
        let after = found("lead@acme.test").await;
        assert_eq!(after.len(), 1, "only the acknowledgements keep the address: {after:?}");
        assert!(after[0].contains("ack"), "{after:?}");
        assert!(answer.to_string().contains("proof that a notice was read"), "the answer says why they stay: {answer}");
        assert!(!found("dev@acme.test").await.is_empty(), "the others' stay");
    });
}

#[test]
fn announcements_have_their_own_kind_a_plain_title_and_tell_only_those_who_may_read() {
    run(async {
        let t = boot("kind").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let quiet = t.user("quiet@acme.test", &["Intranet Member"]).await;
        let outsider = t.user("outsider@acme.test", &[]).await;
        {
            let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
            for (user, channel) in [(quiet.user, "off"), (ben.user, "email")] {
                sqlx::query("insert into notification_pref (tenant_id, user_id, kind, channel) values ($1, $2, $3, $4)")
                    .bind(t.tenant)
                    .bind(user)
                    .bind(KIND)
                    .bind(channel)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
            }
            tx.commit().await.unwrap();
        }
        let news = t.insert(&editor, "Announcement", json!({"title": "Office closed Friday", "body": "Back Monday"})).await;
        let done = t.act(&editor, id_of(&news), "publish").await.expect("published");
        assert_eq!(
            notices(&t, ana.user).await,
            [("Office closed Friday".to_string(), "digest".to_string())],
            "the title as written, in the daily digest by default"
        );
        assert_eq!(notices(&t, ben.user).await, [("Office closed Friday".to_string(), "email".to_string())], "as they chose");
        assert!(notices(&t, quiet.user).await.is_empty(), "turned off for this kind alone");
        assert!(notices(&t, outsider.user).await.is_empty(), "someone who cannot open it is not told its title");
        // The admin, the editor, ana and ben were told; quiet chose not to be; the outsider may not read it.
        assert_eq!(done["told"], json!(4), "{done}");
        let own = t.get("Announcement", id_of(&news)).await;
        assert_eq!(own["status"], "Published");
    });
}

#[test]
fn text_is_searched_within_what_one_may_read() {
    run(async {
        let t = boot("search").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let eng = t.insert(&editor, "IntranetSpace", json!({"space_name": "Engineering", "description": "Where the plumbing is discussed", "visibility": "Members", "members": [{"user_email": "ana@acme.test"}]})).await;
        let team = t.insert(&editor, "Announcement", json!({"title": "Heads up", "body": "A release freeze starts Monday", "space": eng["id"]})).await;
        let all = t.insert(&editor, "Announcement", json!({"title": "Lunch", "body": "Pizza on the roof"})).await;
        t.act(&editor, id_of(&team), "publish").await.expect("published");
        t.act(&editor, id_of(&all), "publish").await.expect("published");
        let search = |who: &Ctx, entity: &'static str, word: &str| {
            let (k, who, word) = (t.k.clone(), who.clone(), word.to_string());
            async move { k.list(&who, entity, &ListQuery { search: Some(word), ..Default::default() }).await.expect("search").rows.len() }
        };
        assert_eq!(search(&ana, "Announcement", "freeze").await, 1, "a member finds it by a word of its text");
        assert_eq!(search(&ben, "Announcement", "freeze").await, 0, "someone outside the space does not");
        assert_eq!(search(&ben, "Announcement", "pizza").await, 1, "everyone finds the company's");
        assert_eq!(search(&ana, "IntranetSpace", "plumbing").await, 1, "a space is found by a word of its description");
        assert_eq!(search(&ben, "IntranetSpace", "plumbing").await, 0, "not by someone who may not see it");
    });
}

#[test]
fn the_three_actions_say_what_done_means_and_pass_the_gate() {
    run(async {
        let t = boot("gate").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let caps = t.k.catalog(&editor);
        for name in ["publish", "archive", "acknowledge"] {
            let id = format!("intranet.announcement.{name}");
            let cap = caps.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id} is in the catalog"));
            assert!(!cap.completion.ends_with("is done, committed with this receipt"), "{id} says what done means: {}", cap.completion);
            assert!(cap.effect.changes(), "{id}");
        }
        let policy = t.insert(&editor, "Announcement", json!({"title": "Policy", "body": "Read it", "needs_acknowledgement": true})).await;
        let policy = policy["id"].clone();
        let call = |who: &Ctx, name: &str, key: Option<&str>| {
            let (k, who) = (t.k.clone(), who.clone());
            let mut inv = Invocation::new(format!("intranet.announcement.{name}"), json!({"id": policy}));
            if let Some(key) = key {
                inv = inv.key(key);
            }
            async move { k.invoke(&who, inv).await }
        };
        assert!(call(&ana, "publish", Some("p1")).await.is_err(), "a member cannot publish through the gate");
        let no_key = format!("{:?}", call(&editor, "publish", None).await);
        assert!(no_key.contains("effect key"), "a change needs the caller's key: {no_key}");
        let done = call(&editor, "publish", Some("p1")).await.expect("published through the gate");
        assert_eq!(done.result["status"], "Published");
        let first = call(&ana, "acknowledge", Some("a1")).await.expect("acknowledged");
        let again = call(&ana, "acknowledge", Some("a1")).await.expect("repeated");
        assert!((!first.repeated, again.repeated) == (true, true), "a repeat under the same key answers repeated");
        let acks = t.get("Announcement", uid(&policy)).await["acknowledgements"].as_array().unwrap().len();
        assert_eq!(acks, 1, "one acknowledgement");
        let other = call(&ana, "acknowledge", Some("a2")).await.expect("another key");
        assert_eq!(other.result["already"], json!(true), "the same person is not recorded twice");
        assert_eq!(t.get("Announcement", uid(&policy)).await["acknowledgements"].as_array().unwrap().len(), 1);
        call(&editor, "archive", Some("z1")).await.expect("archived through the gate");
    });
}

/// Two people acknowledge at the same moment, one of them twice: each is recorded once. The announcement's row
/// is held, the three calls are seen waiting on it, and then let go together.
#[test]
fn acknowledgements_made_together_are_each_recorded_once() {
    run(async {
        let t = boot("race").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let policy = t.insert(&editor, "Announcement", json!({"title": "Policy", "body": "Read it", "needs_acknowledgement": true})).await;
        let policy = id_of(&policy);
        t.act(&editor, policy, "publish").await.expect("published");
        let mut held = t.k.db.tenant_tx(t.tenant).await.unwrap();
        sqlx::query("select id from e_announcement where tenant_id = $1 and id = $2 for update")
            .bind(t.tenant)
            .bind(policy)
            .fetch_one(&mut *held)
            .await
            .unwrap();
        let mut calls = Vec::new();
        for (who, key) in [(&ana, "a1"), (&ana, "a2"), (&ben, "b1")] {
            let (k, who) = (t.k.clone(), who.clone());
            calls.push(tokio::spawn(async move { k.invoke(&who, Invocation::new("intranet.announcement.acknowledge", json!({"id": policy})).key(key)).await }));
        }
        let mut waiting = 0;
        for _ in 0..1500 {
            // Waiters on one row queue behind each other, so each is blocked by the one before it, not all by the holder.
            waiting = sqlx::query_scalar::<_, i64>(
                "select count(*) from pg_stat_activity where datname = current_database() and cardinality(pg_blocking_pids(pid)) > 0",
            )
            .fetch_one(&mut *held)
            .await
            .unwrap();
            if waiting == 3 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        if waiting != 3 {
            held.commit().await.unwrap();
            let mut said = Vec::new();
            for c in calls {
                said.push(format!("{:?}", c.await.unwrap().map(|r| r.result)));
            }
            panic!("only {waiting} of the three calls were queued on the announcement; they answered {said:?}");
        }
        held.commit().await.unwrap();
        let mut already = 0;
        for c in calls {
            if c.await.unwrap().expect("acknowledged").result["already"] == json!(true) {
                already += 1;
            }
        }
        assert_eq!(already, 1, "of ana's two, one found the other's");
        let mut who: Vec<String> =
            t.get("Announcement", policy).await["acknowledgements"].as_array().unwrap().iter().map(|a| a["user_email"].as_str().unwrap().to_string()).collect();
        who.sort();
        assert_eq!(who, ["ana@acme.test", "ben@acme.test"]);
    });
}

// ───────────────────────────── scheduled announcements ─────────────────────────────

async fn sql(t: &T, q: &'static str, a: Uuid, b: Option<&str>) {
    let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
    let mut query = sqlx::query(q).bind(t.tenant);
    if q.contains("$2") {
        query = query.bind(a);
    }
    if q.contains("$3") {
        query = query.bind(b);
    }
    query.execute(&mut *tx).await.unwrap_or_else(|e| panic!("{q}: {e}"));
    tx.commit().await.unwrap();
}

fn in_hours(h: i64) -> String {
    (chrono::Utc::now() + Duration::hours(h)).to_rfc3339()
}

#[test]
fn scheduled_announcements() {
    run(async {
        let t = boot("sched").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let at = chrono::Utc::now() + Duration::hours(2);
        let draft = |title: &str, extra: Value| {
            let mut v = json!({"title": title, "body": "Soon", "publish_at": at.to_rfc3339()});
            v.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
            v
        };

        // A draft with a future time is scheduled and frozen; unscheduled it is a draft again.
        let none = t.insert(&editor, "Announcement", json!({"title": "No time", "body": "x"})).await;
        refused(t.act(&editor, id_of(&none), "schedule").await, "invalid", "is not available for this document");
        let past = t.insert(&editor, "Announcement", draft("Past", json!({"publish_at": (chrono::Utc::now() - Duration::hours(1)).to_rfc3339()}))).await;
        refused(t.act(&editor, id_of(&past), "schedule").await, "invalid", "choose a time in the future");
        let news = id_of(&t.insert(&editor, "Announcement", draft("Maintenance window", json!({"needs_acknowledgement": true}))).await);
        t.act(&editor, news, "schedule").await.expect("scheduled");
        assert_eq!(t.get("Announcement", news).await["status"], "Scheduled");
        assert!(t.k.update(&editor, "Announcement", news, obj(json!({"title": "Changed"})), None).await.is_err(), "frozen while scheduled");
        assert!(t.k.update(&editor, "Announcement", news, obj(json!({"publish_at": in_hours(5)})), None).await.is_err(), "its time too");
        t.act(&editor, news, "unschedule").await.expect("unscheduled");
        t.k.update(&editor, "Announcement", news, obj(json!({"title": "Maintenance tonight"})), None).await.expect("editable again");
        t.act(&editor, news, "schedule").await.expect("scheduled again");

        // Members do not see it, and nothing happens a minute early.
        assert!(t.seen(&ana).await.is_empty());
        ferrum_app_intranet::maintenance_at(&t.k, t.tenant, at - Duration::minutes(1)).await.expect("upkeep");
        assert_eq!(t.get("Announcement", news).await["status"], "Scheduled");
        assert!(t.seen(&ana).await.is_empty() && notices(&t, ana.user).await.is_empty());

        // At its time it is published once, as its scheduler, whoever runs the upkeep and however many at once.
        let (a, b) = tokio::join!(ferrum_app_intranet::maintenance_at(&t.k, t.tenant, at), ferrum_app_intranet::maintenance_at(&t.k, t.tenant, at));
        a.and(b).expect("two upkeeps");
        let done = t.get("Announcement", news).await;
        assert_eq!((done["status"].clone(), done["published_by"].clone()), (json!("Published"), json!("comms@acme.test")));
        assert_eq!(t.seen(&ana).await, ["Maintenance tonight"]);
        assert_eq!(notices(&t, ana.user).await.len(), 1, "told once");
        ferrum_app_intranet::maintenance_at(&t.k, t.tenant, at + Duration::minutes(5)).await.expect("upkeep");
        assert_eq!(notices(&t, ana.user).await.len(), 1, "and not again");

        // Only editors schedule, through the gate, with a key.
        let later = id_of(&t.insert(&editor, "Announcement", draft("Later", json!({"publish_at": in_hours(9)}))).await);
        refused(t.act(&ana, later, "schedule").await, "forbidden", "");
        let go = |who: &Ctx, name: &str, key: &str| {
            let (k, who, name, key) = (t.k.clone(), who.clone(), name.to_string(), key.to_string());
            async move { k.invoke(&who, Invocation::new(format!("intranet.announcement.{name}"), json!({"id": later})).key(key)).await }
        };
        assert!(go(&ana, "schedule", "s0").await.is_err());
        let first = go(&editor, "schedule", "s1").await.expect("scheduled through the gate");
        let again = go(&editor, "schedule", "s1").await.expect("repeated");
        assert!(!first.repeated && again.repeated);
        go(&editor, "unschedule", "u1").await.expect("unscheduled through the gate");

        // A space switched off sends it back with the reason, to its scheduler alone, and the next upkeep leaves it.
        let space = id_of(&t.insert(&editor, "IntranetSpace", json!({"space_name": "Pilots"})).await);
        let held = id_of(&t.insert(&editor, "Announcement", draft("Hangar", json!({"space": space.to_string()}))).await);
        t.act(&editor, held, "schedule").await.expect("scheduled");
        t.k.update(&editor, "IntranetSpace", space, obj(json!({"active": false})), None).await.expect("switched off");
        let before = notices(&t, editor.user).await.len();
        ferrum_app_intranet::maintenance_at(&t.k, t.tenant, at).await.expect("upkeep");
        let back = t.get("Announcement", held).await;
        assert_eq!(back["status"], "Draft");
        assert!(back["schedule_note"].as_str().unwrap_or_default().contains("not active"), "{back:?}");
        assert_eq!(notices(&t, editor.user).await.len(), before + 1, "the scheduler is told");
        ferrum_app_intranet::maintenance_at(&t.k, t.tenant, at + Duration::minutes(1)).await.expect("upkeep");
        assert_eq!((t.get("Announcement", held).await["status"].clone(), notices(&t, editor.user).await.len()), (json!("Draft"), before + 1));
        assert_eq!(notices(&t, ana.user).await.len(), 1, "nobody else was told");
    });
}

// ───────────────────────────── audiences by role and group, and a space's people ─────────────────────────────

#[test]
fn audiences_by_role_and_group() {
    run(async {
        let t = boot("aud").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        sql(&t, "insert into role (tenant_id, name) values ($1, 'Night Shift')", Uuid::nil(), None).await;
        let ana = t.user("ana@acme.test", &["Intranet Member", "Night Shift"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let chen = t.user("chen@acme.test", &["Intranet Member"]).await;
        let dee = t.user("dee@acme.test", &["Intranet Member", "Night Shift"]).await;
        let late = Uuid::parse_str("00000000-0000-0000-0000-0000000000a1").unwrap();
        sql(&t, "insert into scim_group (tenant_id, id, display_name) values ($1, $2, 'Late')", late, None).await;
        for who in [&dee, &chen] {
            sql(&t, "insert into scim_group_member (tenant_id, group_id, user_id) values ($1, '00000000-0000-0000-0000-0000000000a1', $2)", who.user, None)
                .await;
        }
        let rule = |kind: &str, value: &str| json!({"kind": kind, "value": value});
        let post = |title: &str, rules: Vec<Value>| json!({"title": title, "body": "For some", "audience_rules": rules});
        let emails = |d: &Doc| {
            let mut e: Vec<String> = d["recipients"].as_array().unwrap().iter().map(|r| r["user_email"].as_str().unwrap().to_string()).collect();
            e.sort();
            e
        };
        let seen = |who: &Ctx| {
            let (k, who) = (t.k.clone(), who.clone());
            async move { k.list(&who, "Announcement", &ListQuery::default()).await.expect("list").rows.len() }
        };

        // A role reaches only its holders: they list and open it and are told once; another Member gets not found.
        let night = id_of(&t.insert(&editor, "Announcement", post("Night rota", vec![rule("Role", "Night Shift")])).await);
        let counted = t.act(&editor, night, "audience_check").await.expect("counted");
        assert_eq!(counted["people"], json!(2), "{counted}");
        let before = t.get("Announcement", night).await;
        let done = t.act(&editor, night, "publish").await.expect("published");
        assert_eq!((done["audience"].clone(), done["recipients"].clone()), (json!("Matching people"), json!(2)));
        assert_eq!(emails(&t.get("Announcement", night).await), ["ana@acme.test", "dee@acme.test"]);
        assert_eq!((seen(&ana).await, seen(&dee).await, seen(&ben).await), (1, 1, 0));
        refused(t.k.get(&ben, "Announcement", night, false).await, "not found", "");
        assert_eq!((notices(&t, ana.user).await.len(), notices(&t, ben.user).await.len()), (1, 0));
        // Counting changed nothing, and is for editors.
        assert_eq!(t.get("Announcement", night).await["recipients"], before["recipients"]);
        refused(t.act(&ana, night, "audience_check").await, "forbidden", "");

        // A role and a group together mean both.
        let both = id_of(&t.insert(&editor, "Announcement", post("Late nights", vec![rule("Role", "Night Shift"), rule("Group", "Late")])).await);
        t.act(&editor, both, "publish").await.expect("published");
        assert_eq!(emails(&t.get("Announcement", both).await), ["dee@acme.test"]);

        // People gain and lose it as they join and leave, at the upkeep; nothing changes, nobody is told, twice.
        sql(&t, "insert into user_role (tenant_id, user_id, role) values ($1, $2, 'Night Shift')", chen.user, None).await;
        sql(&t, "delete from user_role where tenant_id = $1 and user_id = $2 and role = 'Night Shift'", ana.user, None).await;
        ferrum_app_intranet::maintenance(&t.k, t.tenant).await.expect("upkeep");
        assert_eq!(emails(&t.get("Announcement", night).await), ["chen@acme.test", "dee@acme.test"]);
        assert!(t.k.get(&chen, "Announcement", night, false).await.is_ok());
        refused(t.k.get(&ana, "Announcement", night, false).await, "not found", "");
        let told = (notices(&t, chen.user).await.len(), notices(&t, ana.user).await.len());
        assert_eq!(told, (2, 1), "chen is told of both; ana's earlier notice stays");
        ferrum_app_intranet::maintenance(&t.k, t.tenant).await.expect("upkeep");
        assert_eq!((notices(&t, chen.user).await.len(), notices(&t, ana.user).await.len()), told, "a second upkeep tells nobody");

        // A space's announcement follows the space's people at once, in the save's own transaction.
        let eng = id_of(
            &t.insert(&editor, "IntranetSpace", json!({"space_name": "Engineering", "visibility": "Members", "members": [{"user_email": "ana@acme.test"}]}))
                .await,
        );
        let freeze = id_of(&t.insert(&editor, "Announcement", json!({"title": "Release freeze", "body": "x", "space": eng.to_string()})).await);
        t.act(&editor, freeze, "publish").await.expect("published");
        assert!(t.k.get(&ana, "Announcement", freeze, false).await.is_ok());
        refused(t.k.get(&ben, "Announcement", freeze, false).await, "not found", "");
        t.k.update(&editor, "IntranetSpace", eng, obj(json!({"members": [{"user_email": "ben@acme.test"}]})), None).await.expect("members changed");
        assert!(t.k.get(&ben, "Announcement", freeze, false).await.is_ok(), "a new member gains it at once");
        refused(t.k.get(&ana, "Announcement", freeze, false).await, "not found", "");
        assert_eq!(notices(&t, ben.user).await.len(), 1);

        // Refused: a space with rules, rules that match nobody, an empty rule.
        let mixed =
            t.k.insert(
                &editor,
                "Announcement",
                obj(json!({"title": "Both", "body": "x", "space": eng.to_string(), "audience_rules": [rule("Role", "Night Shift")]})),
            )
            .await;
        refused(mixed, "invalid", "not both");
        let empty = t.k.insert(&editor, "Announcement", obj(post("Empty", vec![rule("Role", " ")]))).await;
        refused(empty, "invalid", "");
        let nobody = id_of(&t.insert(&editor, "Announcement", post("Nobody", vec![rule("Role", "Nonesuch")])).await);
        refused(t.act(&editor, nobody, "publish").await, "invalid", "nobody matches");

        // Outside people never match, also in a group.
        let guest = t.user("guest@acme.test", &["Intranet Member", "Night Shift"]).await;
        sql(&t, "update app_user set kind = 'guest' where tenant_id = $1 and id = $2", guest.user, None).await;
        let again = id_of(&t.insert(&editor, "Announcement", post("Night rota 2", vec![rule("Role", "Night Shift")])).await);
        t.act(&editor, again, "publish").await.expect("published");
        assert!(!emails(&t.get("Announcement", again).await).contains(&"guest@acme.test".to_string()));

        // One for everyone is untouched by the refresh.
        let open = id_of(&t.insert(&editor, "Announcement", json!({"title": "Hello all", "body": "x"})).await);
        t.act(&editor, open, "publish").await.expect("published");
        ferrum_app_intranet::maintenance(&t.k, t.tenant).await.expect("upkeep");
        let open = t.get("Announcement", open).await;
        assert_eq!((open["audience"].clone(), open["recipients"].as_array().unwrap().len()), (json!("Everyone"), 0));
    });
}
