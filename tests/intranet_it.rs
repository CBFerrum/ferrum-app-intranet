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
