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
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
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
        self.user_as(email, roles, false).await
    }
    /// A person who may ask People's operation: HR's own package grants that to the roles it names; here, an administrator.
    async fn user_as(&self, email: &str, roles: &[&str], admin: bool) -> Ctx {
        let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
        let id = self.k.create_user(&self.admin, email, email, Some("Correct-Horse-9"), &roles, admin).await.expect("user");
        let s = self.k.login(&self.slug, email, "Correct-Horse-9").await.expect("login");
        self.k.load_ctx(self.tenant, id, Some(s.token_version), "it".into()).await.expect("ctx")
    }
    async fn act_on(&self, entity: &str, ctx: &Ctx, id: Uuid, action: &str) -> Result<Value, Error> {
        self.k.run_action(ctx, entity, id, action, Value::Null).await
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
    boot_with(slug, &[]).await
}

/// [`boot`], with the newsletter connector installed and a stand-in for Campaigns' topic when `newsletter`.
async fn boot_with(slug: &str, extras: &[&str]) -> T {
    let (newsletter, people, studio) = (extras.contains(&"newsletter"), extras.contains(&"people"), extras.contains(&"studio"));
    let url = std::env::var("FERRUM_INTRANET_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_intranet_test".into());
    let db = Db::connect(DbConfig { url: url.clone(), max_connections: 16, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists vault cascade; drop schema if exists public cascade; create schema public;").execute(&db.pool).await.expect("reset");
    if newsletter {
        // The real Campaigns keeps secrets in the vault.
        let opener = ferrum_kernel::vault::Opener {
            database_url: url,
            file: "/nonexistent/root.key".into(),
            kdf: ferrum_kernel::vault::Kdf { m_kib: 64, t: 1, p: 1 },
            ..Default::default()
        };
        ferrum_kernel::vault::open(&db, opener, false).await.expect("the vault");
    }
    let mut packages = ferrum_domain::packages().expect("platform packages");
    packages.extend(
        ferrum_app_intranet::packages()
            .expect("app packages")
            .into_iter()
            .filter(|p| (newsletter || p.manifest.package != "intranet_campaigns") && (people || p.manifest.package != "intranet_people")),
    );
    if people {
        // The real People app (its package `hr` alone: the connectors to ERP and payroll are not needed here).
        packages.extend(ferrum_app_hr::packages().expect("hr packages").into_iter().filter(|p| p.name() == "hr"));
    }
    if newsletter {
        // The real Campaigns, with the Mail app it sends through (not its connectors to CRM and ERP).
        packages.extend(ferrum_app_comms::packages().expect("mail packages"));
        packages.extend(ferrum_app_campaigns::packages().expect("campaigns packages").into_iter().filter(|p| p.name() != "campaigns_crm"));
    }
    if studio {
        // Studio arrives after the app (installed later), and the app's dashboard with it.
        packages.extend(ferrum_studio::packages().expect("Studio's packages"));
    }
    let catalog = Catalog::from_packages(packages).expect("catalog");
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    if studio {
        let studio_packages: Vec<String> = ferrum_studio::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
        hooks.app("studio", &studio_packages, ferrum_studio::register).own("studio", &studio_packages);
    }
    // As the server registers an app: inside `hooks.app`, which gives it its handle for calling other apps' operations.
    let own: Vec<String> = ferrum_app_intranet::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
    hooks.app("intranet", &own, ferrum_app_intranet::register);
    hooks.own("intranet", &own);
    if newsletter {
        hooks.app("comms", &[], ferrum_app_comms::register);
        let comms: Vec<String> = ferrum_app_comms::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
        hooks.own("comms", &comms);
        let campaigns: Vec<String> = ferrum_app_campaigns::packages().unwrap().iter().map(|p| p.name().to_string()).collect();
        hooks.app("campaigns", &campaigns, ferrum_app_campaigns::register);
        hooks.own("campaigns", &campaigns);
    }
    if people {
        // In front of People's own hook on Company: a switch that makes the directory refuse, to see what the upkeep does
        // when People does not answer. It answers nothing otherwise.
        hooks.register("Company", Arc::new(PeopleSwitch));
        hooks.app("hr", &["hr".to_string()], ferrum_app_hr::register);
        hooks.own("hr", &["hr".to_string()]);
        for source in ferrum_app_hr::reports() {
            ferrum_domain::reports::add_source(source);
        }
    }
    let settings = KernelSettings { connection_hosts: if newsletter { vec!["127.0.0.1".into()] } else { vec![] }, ..Default::default() };
    let k = Kernel::boot(db, catalog, hooks, settings, None).await.expect("boot");
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let tenant = k
        .create_tenant(NewTenant {
            slug: slug.into(),
            name: "Acme".into(),
            admin_email: "admin@acme.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: {
                let mut p = vec!["intranet".to_string()];
                if newsletter {
                    p.extend(["comms".to_string(), "campaigns".to_string(), "intranet_campaigns".to_string()]);
                }
                if people {
                    p.extend(["hr".to_string(), "intranet_people".to_string()]);
                }
                p
            },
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
    refused(k2, "invalid", "stays as it is");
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
        for (who, key) in [(&ana, "a1"), (&ana, "a2")] {
            let (k, who) = (t.k.clone(), who.clone());
            calls.push(tokio::spawn(async move { k.invoke(&who, Invocation::new("intranet.announcement.acknowledge", json!({"id": policy})).key(key)).await }));
        }
        // Release when both are seen queued; on a machine so loaded that the second has not come within the lock's
        // wait, when the first has been seen (the call the lock timed out is asked again below).
        let started = std::time::Instant::now();
        loop {
            // Waiters on one row queue behind each other, so each is blocked by the one before it, not all by the holder.
            let waiting = sqlx::query_scalar::<_, i64>(
                "select count(*) from pg_stat_activity where datname = current_database() and cardinality(pg_blocking_pids(pid)) > 0",
            )
            .fetch_one(&mut *held)
            .await
            .unwrap();
            assert!(started.elapsed() < std::time::Duration::from_secs(60), "no call was queued on the announcement");
            if waiting >= 2 || (waiting == 1 && started.elapsed() > std::time::Duration::from_secs(7)) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        held.commit().await.unwrap();
        let mut already = 0;
        for (n, c) in calls.into_iter().enumerate() {
            let done = match c.await.unwrap() {
                Err(Error::Unavailable(_)) => {
                    t.k.invoke(&ana, Invocation::new("intranet.announcement.acknowledge", json!({"id": policy})).key(format!("again{n}"))).await
                }
                other => other,
            };
            if done.expect("acknowledged").result["already"] == json!(true) {
                already += 1;
            }
        }
        assert_eq!(already, 1, "of ana's two, one found the other's");
        t.act(&ben, policy, "acknowledge").await.expect("ben acknowledges after");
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
        // Counting changed nothing, and is for editors.
        assert_eq!(t.get("Announcement", night).await["recipients"], before["recipients"]);
        refused(t.act(&ana, night, "audience_check").await, "forbidden", "");
        let done = t.act(&editor, night, "publish").await.expect("published");
        assert_eq!((done["audience"].clone(), done["recipients"].clone()), (json!("Matching people"), json!(2)));
        assert_eq!(emails(&t.get("Announcement", night).await), ["ana@acme.test", "dee@acme.test"]);
        assert_eq!((seen(&ana).await, seen(&dee).await, seen(&ben).await), (1, 1, 0));
        refused(t.k.get(&ben, "Announcement", night, false).await, "not found", "");
        assert_eq!((notices(&t, ana.user).await.len(), notices(&t, ben.user).await.len()), (1, 0));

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

// ───────────────────────────── reactions and comments ─────────────────────────────

/// How many notifications of `kind` `user` holds.
/// A count taken in the workspace's own transaction: `q` has one parameter, the tenant (`$1`).
async fn count_rows(t: &T, q: &'static str) -> i64 {
    let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
    let n: i64 = sqlx::query_scalar(q).bind(t.tenant).fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    n
}

async fn count_kind(t: &T, user: Uuid, kind: &str) -> i64 {
    let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
    let n = sqlx::query_scalar("select count(*) from notification where tenant_id = $1 and user_id = $2 and kind = $3")
        .bind(t.tenant)
        .bind(user)
        .bind(kind)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

async fn react(t: &T, who: &Ctx, announcement: Uuid, symbol: &str) -> Result<Value, Error> {
    t.k.run_action(who, "Announcement", announcement, "react", json!({"symbol": symbol})).await
}

#[test]
fn reactions_and_comments() {
    run(async {
        let t = boot("react").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let eng = id_of(
            &t.insert(&editor, "IntranetSpace", json!({"space_name": "Engineering", "visibility": "Members", "members": [{"user_email": "ana@acme.test"}]}))
                .await,
        );
        let all = id_of(&t.insert(&editor, "Announcement", json!({"title": "Hello", "body": "x"})).await);
        let team = id_of(&t.insert(&editor, "Announcement", json!({"title": "Freeze", "body": "x", "space": eng.to_string()})).await);
        let draft = id_of(&t.insert(&editor, "Announcement", json!({"title": "Later", "body": "x"})).await);
        t.act(&editor, all, "publish").await.expect("published");
        t.act(&editor, team, "publish").await.expect("published");

        // A reader reacts, changes it, and takes it back; the same symbol twice removes it.
        let first = react(&t, &ana, all, "👍").await.expect("reacted");
        assert_eq!((first["symbol"].clone(), first["counts"]["👍"].clone()), (json!("👍"), json!(1)));
        assert_eq!(react(&t, &ben, all, "👍").await.expect("reacted")["counts"]["👍"], json!(2));
        let changed = react(&t, &ana, all, "🎉").await.expect("changed");
        assert_eq!((changed["counts"]["👍"].clone(), changed["counts"]["🎉"].clone()), (json!(1), json!(1)));
        let gone = react(&t, &ana, all, "🎉").await.expect("taken back");
        assert_eq!(gone["symbol"], Value::Null);
        react(&t, &ana, all, "❤️").await.expect("reacted");
        assert_eq!(react(&t, &ana, all, "").await.expect("taken back")["symbol"], Value::Null);

        // One reaction a person, also when two arrive together.
        let (a, b) = tokio::join!(react(&t, &ben, all, "🎉"), react(&t, &ben, all, "💡"));
        a.and(b).expect("both answered");
        let mine = t.get("Announcement", all).await["reactions"].as_array().unwrap().iter().filter(|r| r["user_email"] == "ben@acme.test").count();
        assert_eq!(mine, 1);

        // Only readers react and comment; a symbol not offered, and a draft, are refused.
        refused(react(&t, &ben, team, "👍").await, "not found", "");
        assert!(t.k.add_comment(&ben, "Announcement", team, "hi", &[]).await.is_err());
        t.k.add_comment(&ana, "Announcement", team, "Noted", &[]).await.expect("a reader comments");
        assert_eq!(t.k.comments(&ana, "Announcement", team).await.expect("comments").len(), 1);
        assert!(t.k.comments(&ben, "Announcement", team).await.is_err());
        refused(react(&t, &ana, all, "🦄").await, "invalid", "not one of the reactions offered");
        refused(react(&t, &editor, draft, "👍").await, "invalid", "is not available for this document");

        // Through the gate, with a key: twice is one.
        let call = |who: &Ctx, key: &str| {
            let (k, who) = (t.k.clone(), who.clone());
            let inv = Invocation::new("intranet.announcement.react", json!({"id": all, "params": {"symbol": "👏"}})).key(key);
            async move { k.invoke(&who, inv).await }
        };
        let first = call(&ana, "r1").await.expect("reacted through the gate");
        let again = call(&ana, "r1").await.expect("repeated");
        assert!(!first.repeated && again.repeated);
        let n = t.get("Announcement", all).await["reactions"].as_array().unwrap().iter().filter(|r| r["user_email"] == "ana@acme.test").count();
        assert_eq!(n, 1);

        // An erasure takes the person's reactions.
        t.k.erase_personal_data(&t.admin, "ana@acme.test", "her request").await.expect("erasure");
        let left = t.get("Announcement", all).await["reactions"].as_array().unwrap().iter().filter(|r| r["user_email"] == "ana@acme.test").count();
        assert_eq!(left, 0);
    });
}

// ───────────────────────────── members post in spaces ─────────────────────────────

async fn call(t: &T, who: &Ctx, path: &str) -> Result<Value, Error> {
    let site = t.k.hooks.site("intranet").cloned().expect("site registered");
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let query: serde_json::Map<String, Value> =
        query.split('&').filter(|p| !p.is_empty()).filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), json!(v))).collect();
    let req = ferrum_kernel::SiteRequest {
        tenant: t.tenant,
        user: Some(who.clone()),
        method: "GET".into(),
        path: path.into(),
        query,
        headers: serde_json::Map::new(),
        body: vec![],
        client_ip: "203.0.113.9".into(),
    };
    let r = site.handle(&t.k, req).await?;
    Ok(serde_json::from_slice(&r.body).expect("json"))
}

async fn space_act(t: &T, who: &Ctx, space: Uuid, action: &str, params: Value) -> Result<Value, Error> {
    t.k.run_action(who, "IntranetSpace", space, action, params).await
}

#[test]
fn members_post_in_spaces() {
    run(async {
        let t = boot("posts").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let chen = t.user("chen@acme.test", &["Intranet Member"]).await;
        let open = id_of(&t.insert(&editor, "IntranetSpace", json!({"space_name": "Company"})).await);
        let eng = id_of(
            &t.insert(
                &editor,
                "IntranetSpace",
                json!({"space_name": "Engineering", "visibility": "Members", "members": [{"user_email": "ana@acme.test"}, {"user_email": "ben@acme.test"}]}),
            )
            .await,
        );

        // Joining an open space once, leaving it; a members-only space is not joined; the owner does not leave.
        space_act(&t, &ana, open, "join", Value::Null).await.expect("joined");
        space_act(&t, &ana, open, "join", Value::Null).await.expect("joined again");
        let members = |space: Uuid| {
            let t = &t;
            async move { t.get("IntranetSpace", space).await["members"].as_array().unwrap().len() }
        };
        assert_eq!(members(open).await, 1, "a member once");
        space_act(&t, &ana, open, "leave", Value::Null).await.expect("left");
        assert_eq!(members(open).await, 0);
        refused(space_act(&t, &chen, eng, "join", Value::Null).await, "not found", "");
        refused(space_act(&t, &editor, open, "leave", Value::Null).await, "invalid", "the owner keeps the space");

        // Members write only through the action.
        let direct = t.k.insert(&ana, "SpacePost", obj(json!({"space": eng.to_string(), "body": "x"}))).await;
        assert!(direct.is_err());
        // Administrators too: the record's read-only fields refuse a direct write first, and its hook (only the action
        // may write a post) is a second layer behind them: the proofs take each away alone and both.
        assert!(t.k.insert(&t.admin, "SpacePost", obj(json!({"space": eng.to_string(), "body": "x"}))).await.is_err());
        assert!(t.k.list(&ana, "SpacePost", &ListQuery::default()).await.map(|l| l.rows.is_empty()).unwrap_or(true));
        // Judged by what is stored, not by what was answered: a layer that drops the write without an error shows here.
        let stored = count_rows(&t, "select count(*) from e_space_post where tenant_id = $1").await;
        assert_eq!(stored, 0, "no post exists that the Post action did not write");

        // A member posts and the others are told, the author is not.
        let said = space_act(&t, &ana, eng, "post", json!({"body": "Deploy at noon"})).await.expect("posted");
        let first_post = uid(&said["post"]);
        let stored = count_rows(&t, "select count(*) from e_space_post where tenant_id = $1").await;
        assert_eq!(stored, 1, "the action wrote one post");
        // Nobody changes a post directly, the administrator included: whatever is answered, it reads as it was written.
        let _ = t.k.update(&t.admin, "SpacePost", first_post, obj(json!({"body": "edited"})), None).await;
        assert_eq!(t.get("SpacePost", first_post).await["body"], json!("Deploy at noon"), "a post is changed by nobody");
        assert_eq!(said["told"], json!(2), "the owner and ben: {said}");
        assert_eq!(
            (
                count_kind(&t, ben.user, "intranet.post").await,
                count_kind(&t, editor.user, "intranet.post").await,
                count_kind(&t, ana.user, "intranet.post").await
            ),
            (1, 1, 0)
        );
        refused(space_act(&t, &chen, eng, "post", json!({"body": "let me in"})).await, "not found", "");
        refused(space_act(&t, &ana, eng, "post", json!({"body": "  "})).await, "invalid", "");

        // Only people of the space read its posts, as the space is now.
        let posts = call(&t, &ana, &format!("/spaces/{eng}/posts")).await.expect("a member reads");
        assert_eq!((posts["posts"].as_array().unwrap().len(), posts["can_post"].clone()), (1, json!(true)));
        assert!(call(&t, &chen, &format!("/spaces/{eng}/posts")).await.is_err(), "outside a members-only space: not found");
        t.k.update(&editor, "IntranetSpace", eng, obj(json!({"members": [{"user_email": "ana@acme.test"}]})), None).await.expect("ben removed");
        assert!(call(&t, &ben, &format!("/spaces/{eng}/posts")).await.is_err(), "no stale access once removed");

        // A space where members do not post: a member is refused, its owner posts.
        t.k.update(&editor, "IntranetSpace", eng, obj(json!({"members_post": false})), None).await.expect("closed to members");
        refused(space_act(&t, &ana, eng, "post", json!({"body": "again"})).await, "forbidden", "");
        space_act(&t, &editor, eng, "post", json!({"body": "From the owner"})).await.expect("the owner posts");
        t.k.update(
            &editor,
            "IntranetSpace",
            eng,
            obj(json!({"members_post": true, "members": [{"user_email": "ana@acme.test"}, {"user_email": "ben@acme.test"}]})),
            None,
        )
        .await
        .expect("reopened");

        // Removal: the author, the owner or an editor of the space; not another member. The text stays from those
        // who may not remove.
        let ben_post = uid(&space_act(&t, &ben, eng, "post", json!({"body": "Ben's note"})).await.expect("posted")["post"]);
        let ana_post = posts["posts"][0]["id"].as_str().unwrap().to_string();
        refused(space_act(&t, &ben, eng, "remove_post", json!({"post": ana_post, "reason": "mine"})).await, "forbidden", "");
        space_act(&t, &editor, eng, "remove_post", json!({"post": ana_post, "reason": "outdated"})).await.expect("the owner removes");
        space_act(&t, &editor, eng, "remove_post", json!({"post": ana_post, "reason": "outdated"})).await.expect("removing again changes nothing");
        space_act(&t, &ben, eng, "remove_post", json!({"post": ben_post.to_string(), "reason": "typo"})).await.expect("the author removes");
        let as_ben = call(&t, &ben, &format!("/spaces/{eng}/posts")).await.expect("read");
        let gone = as_ben["posts"].as_array().unwrap().iter().find(|p| p["id"] == json!(ana_post)).unwrap().clone();
        assert_eq!((gone["removed"].clone(), gone["body"].clone()), (json!(true), Value::Null), "readers do not get its text");
        let as_owner = call(&t, &editor, &format!("/spaces/{eng}/posts")).await.expect("read");
        let seen = as_owner["posts"].as_array().unwrap().iter().find(|p| p["id"] == json!(ana_post)).unwrap().clone();
        assert_eq!(seen["body"], json!("Deploy at noon"), "its owner keeps the text");

        // The feed is my spaces' posts, newest first, paged by time; removed ones are left out.
        for n in 1..=3 {
            space_act(&t, &ana, eng, "post", json!({"body": format!("Post {n}")})).await.expect("posted");
        }
        let page = call(&t, &ana, "/feed?limit=2").await.expect("feed");
        let bodies: Vec<String> = page["posts"].as_array().unwrap().iter().map(|p| p["body"].as_str().unwrap().to_string()).collect();
        assert_eq!(bodies, ["Post 3", "Post 2"]);
        let next = page["next"].as_str().expect("more").to_string();
        let rest = call(&t, &ana, &format!("/feed?limit=50&before={next}")).await.expect("feed");
        assert!(rest["posts"].as_array().unwrap().iter().all(|p| p["removed"] == json!(false)));
        assert!(rest["posts"][0]["body"] == json!("Post 1") || rest["posts"][0]["body"] == json!("From the owner"));

        // Through the gate, with a key: twice is one post.
        let go = |key: &str| {
            let (k, who) = (t.k.clone(), ana.clone());
            let inv = Invocation::new("intranet.intranet_space.post", json!({"id": eng, "params": {"body": "Once"}})).key(key);
            async move { k.invoke(&who, inv).await }
        };
        let (one, two) = (go("k1").await.expect("posted"), go("k1").await.expect("repeated"));
        assert!(!one.repeated && two.repeated);
        let once = call(&t, &ana, &format!("/spaces/{eng}/posts?limit=50")).await.unwrap()["posts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["body"] == json!("Once"))
            .count();
        assert_eq!(once, 1);

        // Erasing an author blanks their posts.
        t.k.erase_personal_data(&t.admin, "ana@acme.test", "her request").await.expect("erasure");
        let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
        let left: i64 = sqlx::query_scalar(
            "select count(*) from e_space_post where tenant_id = $1 and (author ilike '%ana@acme.test%' or body in ('Post 1', 'Post 2', 'Post 3', 'Once'))",
        )
        .bind(t.tenant)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(left, 0);
    });
}

/// Leaving a members-only space takes its announcements away at once, in the leave's own transaction (the member
/// table is written without the save hook, so the leave refreshes the announcements itself).
#[test]
fn leaving_a_members_only_space_takes_its_announcements_away() {
    run(async {
        let t = boot("leave").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let eng = id_of(
            &t.insert(
                &editor,
                "IntranetSpace",
                json!({"space_name": "Engineering", "visibility": "Members", "members": [{"user_email": "ana@acme.test"}, {"user_email": "ben@acme.test"}]}),
            )
            .await,
        );
        let freeze = id_of(&t.insert(&editor, "Announcement", json!({"title": "Release freeze", "body": "x", "space": eng.to_string()})).await);
        t.act(&editor, freeze, "publish").await.expect("published");
        assert_eq!((t.seen(&ana).await.len(), t.seen(&ben).await.len()), (1, 1));
        assert!(t.k.get(&ana, "Announcement", freeze, false).await.is_ok());

        space_act(&t, &ana, eng, "leave", Value::Null).await.expect("left");
        refused(t.k.get(&ana, "Announcement", freeze, false).await, "not found", "");
        assert_eq!((t.seen(&ana).await.len(), t.seen(&ben).await.len()), (0, 1), "she loses it, he keeps it");
        let mut recipients: Vec<String> =
            t.get("Announcement", freeze).await["recipients"].as_array().unwrap().iter().map(|r| r["user_email"].as_str().unwrap().to_string()).collect();
        recipients.sort();
        assert_eq!(recipients, ["ben@acme.test", "comms@acme.test"], "the space's owner and ben, not ana");
    });
}

// ───────────────────────────── translations ─────────────────────────────

#[test]
fn translations() {
    run(async {
        let t = boot("lang").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let tr = |l: &str| json!({"language": l, "title": "Fechado", "body": "Fechado sexta"});
        let news = |extra: Value| {
            let mut v = json!({"title": "Closed Friday", "body": "x", "language": "en"});
            v.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
            v
        };
        // Once a language, well formed, and not the announcement's own; the usual case is kept.
        refused(t.k.insert(&editor, "Announcement", obj(news(json!({"translations": [tr("pt"), tr("PT")]})))).await, "invalid", "twice");
        refused(t.k.insert(&editor, "Announcement", obj(news(json!({"translations": [tr("x1y")]})))).await, "invalid", "language tag");
        refused(t.k.insert(&editor, "Announcement", obj(news(json!({"translations": [tr("en")]})))).await, "invalid", "written in");
        let made = t.insert(&editor, "Announcement", news(json!({"translations": [tr("pt-br"), tr("hi")]}))).await;
        let langs: Vec<String> = made["translations"].as_array().unwrap().iter().map(|r| r["language"].as_str().unwrap().to_string()).collect();
        assert_eq!(langs, ["pt-BR", "hi"]);

        // Frozen once published, and read with the record.
        let id = id_of(&made);
        t.act(&editor, id, "publish").await.expect("published");
        // Refused, or ignored as a field that cannot change: either way the translations are as they were.
        let _ = t.k.update(&editor, "Announcement", id, obj(json!({"translations": [tr("fr")]})), None).await;
        let kept: Vec<String> =
            t.get("Announcement", id).await["translations"].as_array().unwrap().iter().map(|r| r["language"].as_str().unwrap().to_string()).collect();
        assert_eq!(kept, ["pt-BR", "hi"]);
        t.k.update(&editor, "Announcement", id, obj(json!({"pinned": true})), None).await.expect("pinned still changes");
        let read = t.k.get(&ana, "Announcement", id, false).await.expect("a reader reads it");
        assert_eq!(read["translations"].as_array().unwrap().len(), 2);
    });
}

// ───────────────────────────── files ─────────────────────────────

/// Uploaded files in memory (the server gives the kernel S3 or a disk).
struct MemFiles(Mutex<HashMap<String, Vec<u8>>>);

#[async_trait::async_trait]
impl ferrum_kernel::files::FileStore for MemFiles {
    async fn put(&self, key: &str, data: &[u8]) -> ferrum_kernel::Result<()> {
        self.0.lock().unwrap().insert(key.into(), data.to_vec());
        Ok(())
    }
    async fn get(&self, key: &str) -> ferrum_kernel::Result<Vec<u8>> {
        self.0.lock().unwrap().get(key).cloned().ok_or_else(|| Error::NotFound("file".into()))
    }
    async fn delete(&self, key: &str) -> ferrum_kernel::Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[test]
fn files_on_announcements() {
    run(async {
        let t = boot("files").await;
        t.k.set_file_store(Arc::new(MemFiles(Mutex::new(HashMap::new()))));
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let eng = id_of(
            &t.insert(&editor, "IntranetSpace", json!({"space_name": "Engineering", "visibility": "Members", "members": [{"user_email": "ana@acme.test"}]}))
                .await,
        );
        let stored = |name: &'static str, kind: &'static str| {
            let (k, who) = (t.k.clone(), editor.clone());
            async move { format!("/files/{}", k.store_file(&who, None, name, kind, b"data").await.expect("stored")["id"].as_str().unwrap()) }
        };
        let (pic, rota) = (stored("lobby.png", "image/png").await, stored("rota.pdf", "application/pdf").await);

        // A draft takes files and remembers their names and types, as the platform stored them.
        let made = t.insert(&editor, "Announcement", json!({"title": "Tour", "body": "x", "space": eng.to_string(), "files": [{"file": pic, "caption": "Lobby", "file_name": "typed.exe"}, {"file": rota}]})).await;
        let rows = made["files"].as_array().unwrap().clone();
        assert_eq!(
            (rows[0]["file_name"].clone(), rows[0]["content_type"].clone(), rows[1]["content_type"].clone()),
            (json!("lobby.png"), json!("image/png"), json!("application/pdf"))
        );

        // Refused: not a stored file, the same file twice, more than twenty.
        refused(
            t.k.insert(&editor, "Announcement", obj(json!({"title": "A", "body": "x", "files": [{"file": "https://evil.test/x.png"}]}))).await,
            "invalid",
            "upload the file here",
        );
        refused(
            t.k.insert(&editor, "Announcement", obj(json!({"title": "B", "body": "x", "files": [{"file": pic}, {"file": pic}]}))).await,
            "invalid",
            "already",
        );
        let many: Vec<Value> = (0..21).map(|_| json!({"file": pic})).collect();
        assert!(t.k.insert(&editor, "Announcement", obj(json!({"title": "C", "body": "x", "files": many}))).await.is_err());

        // Those who read the announcement read its files; others do not.
        let id = id_of(&made);
        t.act(&editor, id, "publish").await.expect("published");
        let file = Uuid::parse_str(pic.trim_start_matches("/files/")).unwrap();
        assert!(t.k.read_file(&ana, file).await.is_ok(), "a member of the space reads it");
        assert!(t.k.read_file(&ben, file).await.is_err(), "someone outside the space does not");

        // Frozen once published; the pin still changes.
        // Refused, or ignored as a field that cannot change: either way the files are as they were. Two layers hold this
        // (the platform's read-only rule on the table, and the hook's check): the assertions read what is stored, so the
        // test fails when both are out, whatever is answered.
        let third = stored("third.png", "image/png").await;
        let file_ids = |doc: Doc| -> Vec<String> { doc["files"].as_array().unwrap().iter().map(|f| f["file"].as_str().unwrap().to_string()).collect() };
        let before = file_ids(t.get("Announcement", id).await);
        assert_eq!(before, [pic.clone(), rota.clone()]);
        let _ = t.k.update(&editor, "Announcement", id, obj(json!({"files": [{"file": pic}, {"file": rota}, {"file": third}]})), None).await;
        assert_eq!(file_ids(t.get("Announcement", id).await), before, "a file is not added once published");
        let _ = t.k.update(&editor, "Announcement", id, obj(json!({"files": [{"file": rota}]})), None).await;
        assert_eq!(file_ids(t.get("Announcement", id).await), before, "a file is not removed once published");
        let _ = t.k.update(&editor, "Announcement", id, obj(json!({"files": [{"file": third}, {"file": rota}]})), None).await;
        assert_eq!(file_ids(t.get("Announcement", id).await), before, "a file is not replaced once published");
        t.k.update(&editor, "Announcement", id, obj(json!({"pinned": true})), None).await.expect("pinned");
    });
}

// ───────────────────────────── the newsletter ─────────────────────────────

// The newsletter is tested against the real Campaigns app (a dev-dependency): its `send_issue` makes no contact, so the
// colleagues are made contacts first, and what it did is read from its own records.

async fn topic(t: &T, name: &str) -> Uuid {
    id_of(&t.insert(&t.admin, "MarketingTopic", json!({"topic_name": name, "category": "Promotional"})).await)
}

/// How many of Campaigns' email campaigns are named like `name`.
async fn issue_campaigns(t: &T, name: &str) -> i64 {
    let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
    let n: i64 = sqlx::query_scalar("select count(*) from e_email_campaign where tenant_id = $1 and campaign_name like $2")
        .bind(t.tenant)
        .bind(name)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

#[test]
fn a_newsletter_goes_through_campaigns() {
    run(async {
        let t = boot_with("news", &["newsletter"]).await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        let ana = t.user("ana@acme.test", &["Intranet Member"]).await;
        let _skip = t.user("skip@acme.test", &["Intranet Member"]).await;
        // Campaigns mails only its contacts, under their consent: the admin, comms and ana are, skip@ is not.
        t.insert(&t.admin, "CommsSettings", json!({"public_url": "https://erp.acme.test/"})).await;
        // An outgoing account (nothing is sent here: the upkeep of Campaigns does not run).
        t.insert(
            &t.admin,
            "EmailAccount",
            json!({"account_name": "News", "email_address": "news@acme.test", "display_name": "Acme News", "default_outgoing": true, "smtp_host": "127.0.0.1", "smtp_port": 2525, "smtp_security": "None"}),
        )
        .await;
        t.insert(&t.admin, "CampaignSettings", json!({"postal_address": "Acme Ltd\n1 Main Street, Springfield"})).await;
        for e in ["admin@acme.test", "comms@acme.test", "ana@acme.test"] {
            t.insert(&t.admin, "MarketingContact", json!({"email": e})).await;
        }
        let eng = id_of(
            &t.insert(&editor, "IntranetSpace", json!({"space_name": "Engineering", "visibility": "Members", "members": [{"user_email": "ana@acme.test"}]}))
                .await,
        );
        let open = id_of(&t.insert(&editor, "Announcement", json!({"title": "Office closed Friday", "body": "Back Monday. ".repeat(60)})).await);
        t.act(&editor, open, "publish").await.expect("published");
        let team = id_of(&t.insert(&editor, "Announcement", json!({"title": "Freeze", "body": "x", "space": eng.to_string()})).await);
        t.act(&editor, team, "publish").await.expect("published");
        let draft = id_of(&t.insert(&editor, "Announcement", json!({"title": "Later", "body": "x"})).await);
        let topic = topic(&t, "Company news").await;
        let issue = |title: &str, items: Vec<Uuid>, extra: Value| {
            let mut v =
                json!({"title": title, "topic": topic.to_string(), "items": items.iter().map(|a| json!({"announcement": a.to_string()})).collect::<Vec<_>>()});
            v.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
            v
        };

        // Only announcements for everyone are items: a members-only one and a draft are refused at save.
        refused(t.k.insert(&editor, "Newsletter", obj(issue("Bad", vec![team], json!({})))).await, "invalid", "only announcements for everyone");
        refused(t.k.insert(&editor, "Newsletter", obj(issue("Bad", vec![draft], json!({})))).await, "invalid", "only announcements for everyone");
        refused(t.k.insert(&editor, "Newsletter", obj(issue("Bad", vec![open, open], json!({})))).await, "invalid", "already");

        // Only editors send; once, through the gate with a key; a repeat repeats.
        let news = id_of(&t.insert(&editor, "Newsletter", issue("November news", vec![open], json!({}))).await);
        assert!(t.k.run_action(&ana, "Newsletter", news, "send", Value::Null).await.is_err());
        let go = |key: &str| {
            let (k, who) = (t.k.clone(), editor.clone());
            let inv = Invocation::new("intranet_campaigns.newsletter.send", json!({"id": news})).key(key);
            async move { k.invoke(&who, inv).await }
        };
        let sent = go("n1").await.expect("sent");
        assert_eq!(
            (sent.result["status"].clone(), sent.result["accepted"].clone(), sent.result["skipped"].clone()),
            (json!("Sent"), json!(3), json!(1)),
            "admin, comms, ana; skip@ is left out by Campaigns"
        );
        assert!(go("n1").await.expect("repeated").repeated);
        refused(t.k.run_action(&editor, "Newsletter", news, "send", Value::Null).await, "invalid", "is not available for this document");
        assert_eq!(issue_campaigns(&t, &format!("Issue Company news: intranet:{news}:0")).await, 1, "one campaign for the reference");
        assert!(t.k.update(&editor, "Newsletter", news, obj(json!({"title": "Changed"})), None).await.is_err(), "a sent newsletter stays as sent");

        // An audience narrows who gets it.
        let narrow = id_of(&t.insert(&editor, "Newsletter", issue("Engineering news", vec![open], json!({"space": eng.to_string()}))).await);
        let sent = t.act_on("Newsletter", &editor, narrow, "send").await.expect("sent");
        assert_eq!((sent["accepted"].clone(), sent["skipped"].clone()), (json!(2), json!(0)), "the space's owner and member: {sent}");

        // A refusal by Campaigns sends nothing and keeps the draft; an item archived since it was chosen is refused.
        let nope = self::topic(&t, "Refusing").await;
        t.k.update(&t.admin, "MarketingTopic", nope, obj(json!({"enabled": false})), None).await.expect("turned off");
        let refused_one = id_of(
            &t.insert(&editor, "Newsletter", {
                let mut v = issue("Refused", vec![open], json!({}));
                v["topic"] = json!(nope.to_string());
                v
            })
            .await,
        );
        let before = issue_campaigns(&t, "Issue %").await;
        assert!(t.act_on("Newsletter", &editor, refused_one, "send").await.is_err());
        let after = issue_campaigns(&t, "Issue %").await;
        assert_eq!((after, t.get("Newsletter", refused_one).await["status"].clone()), (before, json!("Draft")));
        let late = id_of(&t.insert(&editor, "Announcement", json!({"title": "Gone soon", "body": "x"})).await);
        t.act(&editor, late, "publish").await.expect("published");
        let stale = id_of(&t.insert(&editor, "Newsletter", issue("Stale", vec![late], json!({}))).await);
        t.act(&editor, late, "archive").await.expect("archived");
        refused(t.act_on("Newsletter", &editor, stale, "send").await, "invalid", "no longer published");
        assert_eq!(t.get("Newsletter", stale).await["status"], "Draft");
    });
}

#[test]
fn without_the_connector_there_is_no_newsletter() {
    run(async {
        let t = boot("alone").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        assert!(t.k.insert(&editor, "Newsletter", obj(json!({"title": "x"}))).await.is_err());
        assert!(!t.k.catalog(&editor).iter().any(|c| c.id.starts_with("intranet_campaigns.")));
    });
}

// ───────────────────────────── People: the directory and audiences by department ─────────────────────────────

/// Whether People is made to refuse (see [`PeopleSwitch`]).
static PEOPLE_REFUSES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct PeopleSwitch;

#[async_trait::async_trait]
impl ferrum_kernel::DocHook for PeopleSwitch {
    async fn action(&self, _hc: &mut ferrum_kernel::HookCtx<'_>, name: &str, _doc: &Doc, _params: &Value) -> Result<Option<Value>, Error> {
        if name == "people" && PEOPLE_REFUSES.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Error::Unavailable("People does not answer".into()));
        }
        Ok(None)
    }
}

#[test]
fn people_and_audiences_by_department() {
    run(async {
        let t = boot_with("people", &["people"]).await;
        PEOPLE_REFUSES.store(false, std::sync::atomic::Ordering::SeqCst);
        let editor = t.user_as("comms@acme.test", &["Intranet Editor"], true).await;
        let ana = t.user_as("ana@acme.test", &["Intranet Member"], true).await;
        let ben = t.user("ben@acme.test", &["Intranet Member"]).await;
        let chen = t.user("chen@acme.test", &["Intranet Member"]).await;
        let inr = t.k.list(&t.admin, "Currency", &ListQuery::default()).await.expect("currencies").rows.remove(0);
        let company = t.insert(&t.admin, "Company", json!({"company_name": "Acme", "abbr": "AC", "default_currency": inr["id"]})).await;
        let mut ids = HashMap::new();
        for d in ["Sales", "Support"] {
            ids.insert(d, t.insert(&t.admin, "Department", json!({"department_name": d, "company": company["id"]})).await["id"].clone());
        }
        for b in ["Pune", "Delhi"] {
            ids.insert(b, t.insert(&t.admin, "Branch", json!({"branch_name": b})).await["id"].clone());
        }
        let hire = |first: &'static str, dept: &'static str, branch: &'static str| {
            let (t, company, dept, branch) = (&t, company["id"].clone(), ids[dept].clone(), ids[branch].clone());
            async move {
                let user = format!("{}@acme.test", first.to_lowercase());
                t.insert(
                    &t.admin,
                    "Employee",
                    json!({"first_name": first, "last_name": "Test", "company": company, "date_of_joining": "2024-06-01", "user": user, "department": dept, "branch": branch, "company_email": format!("{}@work.test", first.to_lowercase())}),
                )
                .await
            }
        };
        hire("Ana", "Sales", "Pune").await;
        let ben_emp = hire("Ben", "Sales", "Delhi").await;
        let chen_emp = hire("Chen", "Support", "Pune").await;

        // The directory is People's, asked as the person (an administrator here: People lets a workspace role naming its
        // action or an administrator ask); neither the sign-in address nor a phone is sent. Someone People does not let ask has none.
        let dir = call(&t, &ana, "/people").await.expect("directory");
        assert_eq!((dir["available"].clone(), dir["people"].as_array().unwrap().len()), (json!(true), 3), "{dir}");
        assert!(dir["people"][0].get("user").is_none());
        assert_eq!(call(&t, &ana, "/people?department=sales").await.unwrap()["people"].as_array().unwrap().len(), 2);
        assert_eq!(call(&t, &ben, "/people").await.expect("answers")["available"], json!(false), "a member People does not let ask has no directory");

        // A department reaches its people who sign in, asked as the system (it needs the sign-in address); with a role it means both.
        let rule = |kind: &str, value: &str| json!({"kind": kind, "value": value});
        let post = |title: &str, rules: Vec<Value>| json!({"title": title, "body": "x", "audience_rules": rules});
        let sales = id_of(&t.insert(&editor, "Announcement", post("Sales news", vec![rule("Department", "Sales")])).await);
        t.act(&editor, sales, "publish").await.expect("published");
        let emails = |d: &Doc| {
            let mut e: Vec<String> = d["recipients"].as_array().unwrap().iter().map(|r| r["user_email"].as_str().unwrap().to_string()).collect();
            e.sort();
            e
        };
        assert_eq!(emails(&t.get("Announcement", sales).await), ["ana@acme.test", "ben@acme.test"], "the editor needs no right on People to name a department");
        assert!(t.k.get(&chen, "Announcement", sales, false).await.is_err());

        // A transfer moves it at the upkeep; a refusal by People leaves the recipients as they were.
        t.k.update(&t.admin, "Employee", id_of(&ben_emp), obj(json!({"department": ids["Support"]})), None).await.expect("transferred");
        t.k.update(&t.admin, "Employee", id_of(&chen_emp), obj(json!({"department": ids["Sales"]})), None).await.expect("transferred");
        ferrum_app_intranet::maintenance(&t.k, t.tenant).await.expect("upkeep");
        assert_eq!(emails(&t.get("Announcement", sales).await), ["ana@acme.test", "chen@acme.test"]);
        assert!(t.k.get(&ben, "Announcement", sales, false).await.is_err());
        PEOPLE_REFUSES.store(true, std::sync::atomic::Ordering::SeqCst);
        t.k.update(&t.admin, "Employee", id_of(&ben_emp), obj(json!({"department": ids["Sales"]})), None).await.expect("transferred back");
        let _ = ferrum_app_intranet::maintenance(&t.k, t.tenant).await;
        assert_eq!(emails(&t.get("Announcement", sales).await), ["ana@acme.test", "chen@acme.test"], "People did not answer: nobody was taken away or added");
        PEOPLE_REFUSES.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

#[test]
fn without_the_people_connector_there_is_no_directory() {
    run(async {
        let t = boot("nopeople").await;
        let editor = t.user("comms@acme.test", &["Intranet Editor"]).await;
        assert_eq!(call(&t, &editor, "/people").await.expect("answers")["available"], json!(false));
        refused(
            t.k.insert(&editor, "Announcement", obj(json!({"title": "x", "body": "x", "audience_rules": [{"kind": "Department", "value": "Sales"}]}))).await,
            "invalid",
            "need the Intranet and People connector",
        );
    });
}

// ───────────────────────────── the overview dashboard (S8-A-INT) ─────────────────────────────

#[test]
fn intranet_items_install_and_show_with_an_editors_rights() {
    run(async {
        let t = boot_with("board", &["studio"]).await;
        let author = t.user("comms@acme.test", &["Intranet Editor"]).await;

        // 1. Data first, all dated now: an open space and a members-only one ben is not in; two published announcements (one
        // for everyone, one in the members-only space) and one scheduled for tomorrow; three posts, one removed.
        let eng = id_of(&t.insert(&author, "IntranetSpace", json!({"space_name": "Eng"})).await);
        let board = id_of(
            &t.insert(&author, "IntranetSpace", json!({"space_name": "Board", "visibility": "Members", "members": [{"user_email": "ana@acme.test"}]})).await,
        );
        let hello = id_of(&t.insert(&author, "Announcement", json!({"title": "Hello all", "body": "x"})).await);
        t.act(&author, hello, "publish").await.expect("published");
        let closed = id_of(&t.insert(&author, "Announcement", json!({"title": "Board only", "body": "x", "space": board.to_string()})).await);
        t.act(&author, closed, "publish").await.expect("published");
        let later = id_of(&t.insert(&author, "Announcement", json!({"title": "Tomorrow", "body": "x", "publish_at": in_hours(24)})).await);
        t.act(&author, later, "schedule").await.expect("scheduled");
        let mut posts = Vec::new();
        for n in 1..=3 {
            posts.push(uid(&space_act(&t, &author, eng, "post", json!({"body": format!("Post {n}")})).await.expect("posted")["post"]));
        }
        space_act(&t, &author, eng, "remove_post", json!({"post": posts[2].to_string(), "reason": "typo"})).await.expect("removed");

        // 2. Studio arrives, and the dashboard with it: a bad item would fail this install, named.
        t.k.install_packages(t.tenant, &["studio".into()]).await.expect("Studio arrives, and the dashboard with it");

        // The roles of Studio exist once it is installed.
        let editor = t.user("boss@acme.test", &["Intranet Editor", "Studio User"]).await;
        let ben = t.user("ben@acme.test", &["Intranet Member", "Studio User"]).await;
        let none = t.user("nobody@acme.test", &["Studio User"]).await;

        // 3. Found by its package, as a standard item.
        let listed = ferrum_studio::builder::list(&t.k, &editor, "Dashboard", None, None, Some("intranet")).await.expect("list");
        assert_eq!(listed["rows"].as_array().map(Vec::len), Some(1), "the package's dashboard is found by its package: {listed}");
        assert_eq!((listed["rows"][0]["label"].clone(), listed["rows"][0]["is_standard"].clone()), (json!("Intranet overview"), json!(true)), "{listed}");
        let dash = uid(&listed["rows"][0]["id"]);
        let read = |who: Ctx| {
            let k = t.k.clone();
            async move {
                let r = ferrum_studio::builder::dashboard_read(&k, &who, dash, &serde_json::Map::new(), true).await?;
                Ok::<_, Error>(
                    r["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|i| (i["i"].as_str().unwrap().to_string(), i["widget"].clone()))
                        .collect::<HashMap<String, Value>>(),
                )
            }
        };
        let figure = |v: &Value| -> String { v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()) };
        let rows = |w: &Value| -> Vec<Value> { w["data"]["rows"].as_array().or(w["rows"].as_array()).cloned().unwrap_or_default() };

        // 4. An editor reads everything: two published, one scheduled, two posts (the removed one is not counted), two spaces.
        let seen = read(editor.clone()).await.expect("an editor opens it");
        assert_eq!(figure(&seen["published"]["value"]), "2", "{:?}", seen.get("published"));
        assert_eq!(figure(&seen["scheduled"]["value"]), "1", "{:?}", seen.get("scheduled"));
        assert_eq!(figure(&seen["posts"]["value"]), "2", "the removed post is not counted: {:?}", seen.get("posts"));
        assert_eq!(figure(&seen["spaces"]["value"]), "2", "{:?}", seen.get("spaces"));
        assert_eq!(rows(&seen["by_audience"]).len(), 2, "Everyone 1 and Space members 1: {:?}", seen.get("by_audience"));

        // 5. A member counts only what they may read.
        let mine = read(ben.clone()).await.expect("a member opens it");
        assert_eq!(figure(&mine["published"]["value"]), "1", "the members-only space's announcement is not his: {:?}", mine.get("published"));
        assert_eq!(figure(&mine["spaces"]["value"]), "1", "the members-only space is not his: {:?}", mine.get("spaces"));
        // The dashboard shows each widget with the viewer's own rights: a member cannot read the scheduled announcement, so the
        // card counts none (zero, not the editor's one), and the audience chart holds only what a member may read.
        assert_eq!(figure(&mine["scheduled"]["value"]), "0", "a member does not count what is scheduled: {:?}", mine.get("scheduled"));
        if let Some(w) = mine.get("by_audience") {
            assert_eq!(rows(w).len(), 1, "a member's chart holds only the announcement for everyone: {w:?}");
        }

        // 6. Someone holding none of its roles is not told it exists.
        let e = ferrum_studio::builder::dashboard_read(&t.k, &none, dash, &serde_json::Map::new(), false).await.expect_err("not shared");
        assert_eq!(e.code(), "not_found");
    });
}
