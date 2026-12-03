//! Announcements.
//!
//! * Written as drafts. Published by an Intranet Editor, one goes to everyone; or, in a members-only space, to
//!   its owner and members; or, with audience rules (no space), to the people who hold every role and group the
//!   rules name. Who it went to are its recipients, who alone may read it; those who may read it are told.
//! * A draft with a time is scheduled; the upkeep publishes it once, at its time, as its scheduler.
//! * A published announcement for a space or for rules keeps its recipients current: people who join the
//!   space, role or group gain it (and are told), people who leave lose it, at the next upkeep, and at once
//!   when a space's people change.
//! * Published, it stays as it was posted: only whether it is pinned and when it expires change.
//!   Archived by hand, or the day after it expires.
//! * One that asks is acknowledged by each reader once, with when.
//! * Those told are the people who may open it: each is checked as themselves, so a notification never
//!   carries the title of something its reader cannot read.

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use ferrum_domain::util::{b, id, rows, s, sys};
use ferrum_kernel::{Ctx, Doc, DocHook, Error, FieldError, HookCtx, Kernel, Result, Tx, notify, with_retry};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// The kind of an announcement's notification (`app.yaml`, `shell.notification`): in the bar and the daily digest
/// unless the person chose otherwise for announcements alone.
const KIND: &str = "intranet.announcement";

/// What a published announcement keeps as it was posted.
const POSTED: &[&str] = &["title", "body", "space", "needs_acknowledgement", "publish_at", "language"];

/// Most files and most translations on one announcement.
const MOST_FILES: usize = 20;
const MOST_TRANSLATIONS: usize = 30;

/// A language tag in the usual case (`pt-br` is `pt-BR`), or `None` when it is not one: two or three letters, then
/// parts of two to eight letters or digits joined by `-`.
fn language_tag(raw: &str) -> Option<String> {
    let mut parts = raw.trim().split('-');
    let head = parts.next()?;
    if !(2..=3).contains(&head.len()) || !head.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let mut out = head.to_ascii_lowercase();
    for p in parts {
        if !(2..=8).contains(&p.len()) || !p.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        out.push('-');
        out.push_str(&if p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic()) { p.to_ascii_uppercase() } else { p.to_ascii_lowercase() });
    }
    Some(out)
}

/// The id in a `/files/<id>` address.
fn file_id(address: &str) -> Option<Uuid> {
    address.strip_prefix("/files/")?.parse().ok()
}

/// Most people an audience may name.
const MOST_PEOPLE: i64 = 20000;

/// Scheduled announcements published, and live targeted ones refreshed, in one round of the upkeep.
const DUE_PER_ROUND: i64 = 50;
const REFRESHED_PER_ROUND: i64 = 200;

pub struct AnnouncementHook;

#[async_trait]
impl DocHook for AnnouncementHook {
    fn name(&self) -> &'static str {
        "intranet.announcement"
    }

    async fn before_validate(&self, hc: &mut HookCtx<'_>, doc: &mut Doc) -> Result<()> {
        // Languages in the usual case; a tag that is not one is left for `validate` to refuse.
        if let Some(l) = s(doc, "language").map(str::to_string) {
            doc.insert("language".into(), json!(language_tag(&l).unwrap_or_else(|| l.trim().to_string())));
        }
        if let Some(Value::Array(rows)) = doc.get_mut("translations") {
            for r in rows.iter_mut().filter_map(Value::as_object_mut) {
                if let Some(l) = r.get("language").and_then(Value::as_str).map(str::to_string) {
                    r.insert("language".into(), json!(language_tag(&l).unwrap_or_else(|| l.trim().to_string())));
                }
            }
        }
        // Each file's name and type are what the platform stored, not what was typed.
        if let Some(Value::Array(rows)) = doc.get_mut("files") {
            for r in rows.iter_mut().filter_map(Value::as_object_mut) {
                let stored = match r.get("file").and_then(Value::as_str).and_then(file_id) {
                    Some(f) => {
                        sqlx::query_as::<_, (String, String)>("select file_name, content_type from file_object where tenant_id = $1 and id = $2")
                            .bind(hc.ctx.tenant)
                            .bind(f)
                            .fetch_optional(&mut **hc.tx)
                            .await?
                    }
                    None => None,
                };
                if let Some((name, kind)) = stored {
                    r.insert("file_name".into(), json!(name));
                    r.insert("content_type".into(), json!(kind));
                }
            }
        }
        Ok(())
    }

    async fn validate(&self, hc: &mut HookCtx<'_>, doc: &Doc) -> Result<()> {
        let mut errors = Vec::new();
        let files = rows(doc, "files");
        if files.len() > MOST_FILES {
            errors.push(FieldError::new("files", format!("at most {MOST_FILES} files")));
        }
        let mut seen = std::collections::HashSet::new();
        for (i, f) in files.iter().enumerate() {
            let address = s(f, "file").unwrap_or_default();
            let stored = match file_id(address) {
                Some(id) => {
                    sqlx::query_scalar::<_, i64>("select count(*) from file_object where tenant_id = $1 and id = $2")
                        .bind(hc.ctx.tenant)
                        .bind(id)
                        .fetch_one(&mut **hc.tx)
                        .await?
                        > 0
                }
                None => false,
            };
            if !stored {
                errors.push(FieldError::new("file", "upload the file here").in_row("files", i));
            } else if !seen.insert(address.to_string()) {
                errors.push(FieldError::new("file", "this file is on the announcement already").in_row("files", i));
            }
        }
        let own = s(doc, "language").and_then(language_tag);
        let translations = rows(doc, "translations");
        if translations.len() > MOST_TRANSLATIONS {
            errors.push(FieldError::new("translations", format!("at most {MOST_TRANSLATIONS} translations")));
        }
        let mut languages = std::collections::HashSet::new();
        for (i, tr) in translations.iter().enumerate() {
            let tag = s(tr, "language").unwrap_or_default();
            match language_tag(tag) {
                None => errors.push(FieldError::new("language", "is not a language tag, such as hi, ar or pt-BR").in_row("translations", i)),
                Some(l) if own.as_deref() == Some(l.as_str()) => {
                    errors.push(FieldError::new("language", format!("{l} is the language it is written in")).in_row("translations", i))
                }
                Some(l) if !languages.insert(l.clone()) => {
                    errors.push(FieldError::new("language", format!("{l} is translated twice")).in_row("translations", i))
                }
                Some(_) => {}
            }
        }
        if s(doc, "language").is_some_and(|l| language_tag(l).is_none()) {
            errors.push(FieldError::new("language", "is not a language tag, such as hi, ar or pt-BR"));
        }
        let rules = rows(doc, "audience_rules");
        if id(doc, "space").is_some() && !rules.is_empty() {
            errors.push(FieldError::new("audience_rules", "Choose a space or audience rules, not both"));
        }
        if rules.iter().any(|r| ["Department", "Branch", "Designation"].contains(&s(r, "kind").unwrap_or_default())) && !crate::people::available(hc.ctx) {
            errors.push(FieldError::new("audience_rules", "audiences by department, place or designation need the Intranet and People connector"));
        }
        for kind in ["Department", "Branch", "Designation"] {
            if rules.iter().filter(|r| s(r, "kind") == Some(kind)).count() > 1 {
                errors.push(FieldError::new("audience_rules", format!("name one {} at most: a person is in one", kind.to_lowercase())));
            }
        }
        for (i, r) in rules.iter().enumerate() {
            if s(r, "value").is_none_or(|v| v.trim().is_empty()) {
                errors.push(FieldError::new("value", "name a role or a group").in_row("audience_rules", i));
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(Error::Validation(errors)) }
    }

    async fn validate_change(&self, _hc: &mut HookCtx<'_>, old: Option<&Doc>, doc: &Doc) -> Result<()> {
        let Some(old) = old else { return Ok(()) };
        let changed = |f: &&str| match *f {
            "needs_acknowledgement" => b(old, f) != b(doc, f),
            _ => old.get(*f).unwrap_or(&Value::Null) != doc.get(*f).unwrap_or(&Value::Null),
        };
        // The rows themselves carry ids: compare what they say.
        let said = |d: &Doc, table: &str, fields: &[&str]| -> Vec<Vec<String>> {
            rows(d, table).iter().map(|r| fields.iter().map(|f| s(r, f).unwrap_or_default().to_string()).collect()).collect()
        };
        let table_changed = said(old, "files", &["file"]) != said(doc, "files", &["file"])
            || said(old, "translations", &["language", "title", "body"]) != said(doc, "translations", &["language", "title", "body"])
            || said(old, "audience_rules", &["kind", "value"]) != said(doc, "audience_rules", &["kind", "value"]);
        if s(old, "status").is_some_and(|st| st != "Draft") && (POSTED.iter().any(changed) || table_changed) {
            return Err(Error::invalid("a published announcement stays as it was posted; archive it and post another"));
        }
        Ok(())
    }

    async fn action(&self, hc: &mut HookCtx<'_>, name: &str, doc: &Doc, params: &Value) -> Result<Option<Value>> {
        let announcement = id(doc, "id").ok_or_else(|| Error::internal("an announcement without an id"))?;
        let status = s(doc, "status").unwrap_or("Draft");
        let out = match name {
            "publish" => {
                if status != "Draft" {
                    return Err(Error::invalid(format!("this announcement is {}; only a draft is published", status.to_lowercase())));
                }
                publish_tx(hc.kernel, hc.ctx, hc.tx, doc, announcement, &hc.ctx.email.to_lowercase(), Utc::now()).await?
            }
            "schedule" => {
                if status != "Draft" {
                    return Err(Error::invalid("only a draft is scheduled"));
                }
                let at = publish_at(doc).ok_or_else(|| Error::field("publish_at", "choose the time it is published"))?;
                if at <= Utc::now() + Duration::minutes(1) {
                    return Err(Error::field("publish_at", "choose a time in the future"));
                }
                // An obvious mistake is refused now rather than at night.
                audience_of(hc.kernel, hc.ctx, hc.tx, doc).await?;
                let mut v = Doc::new();
                v.insert("status".into(), json!("Scheduled"));
                v.insert("scheduled_by".into(), json!(hc.ctx.email.to_lowercase()));
                v.insert("schedule_note".into(), Value::Null);
                hc.kernel.set_values_tx(&sys(hc.ctx), hc.tx, "Announcement", announcement, v).await?;
                json!({"status": "Scheduled", "publish_at": at.to_rfc3339()})
            }
            "unschedule" => {
                if status != "Scheduled" {
                    return Err(Error::invalid("only a scheduled announcement is unscheduled"));
                }
                let mut v = Doc::new();
                v.insert("status".into(), json!("Draft"));
                v.insert("scheduled_by".into(), Value::Null);
                hc.kernel.set_values_tx(&sys(hc.ctx), hc.tx, "Announcement", announcement, v).await?;
                json!({"status": "Draft"})
            }
            "react" => {
                if status != "Published" {
                    return Err(Error::invalid("only a published announcement takes reactions"));
                }
                let me = hc.ctx.email.trim().to_lowercase();
                if me.is_empty() {
                    return Err(Error::Forbidden("a reaction is a person's".into()));
                }
                // The symbols are the action's own options, as declared; none or empty takes the reaction back.
                let offered: Vec<String> = hc
                    .entity
                    .def
                    .actions
                    .iter()
                    .find(|a| a.name == "react")
                    .and_then(|a| a.params.iter().find(|p| p.name == "symbol"))
                    .map(|p| p.options.clone())
                    .unwrap_or_default();
                let symbol = params.get("symbol").and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty());
                if let Some(x) = symbol
                    && !offered.iter().any(|o| o == x)
                {
                    return Err(Error::field("symbol", "is not one of the reactions offered"));
                }
                let keep = ["id", "user_email", "symbol", "reacted_at"];
                let mut all: Vec<Doc> =
                    rows(doc, "reactions").into_iter().map(|r| r.into_iter().filter(|(k, _)| keep.contains(&k.as_str())).collect()).collect();
                let at = all.iter().position(|r| s(r, "user_email").is_some_and(|e| e.eq_ignore_ascii_case(&me)));
                let now = json!(Utc::now().to_rfc3339());
                match (at, symbol) {
                    (Some(i), Some(x)) if s(&all[i], "symbol") != Some(x) => {
                        all[i].insert("symbol".into(), json!(x));
                        all[i].insert("reacted_at".into(), now);
                    }
                    (Some(i), _) => {
                        all.remove(i);
                    }
                    (None, Some(x)) => {
                        all.push(Doc::from_iter([("user_email".to_string(), json!(me)), ("symbol".to_string(), json!(x)), ("reacted_at".to_string(), now)]))
                    }
                    (None, None) => {}
                }
                let mine =
                    all.iter().find(|r| s(r, "user_email").is_some_and(|e| e.eq_ignore_ascii_case(&me))).and_then(|r| s(r, "symbol")).map(str::to_string);
                let mut counts: BTreeMap<String, i64> = BTreeMap::new();
                for r in &all {
                    if let Some(x) = s(r, "symbol") {
                        *counts.entry(x.to_string()).or_default() += 1;
                    }
                }
                hc.kernel.set_child_rows_tx(&sys(hc.ctx), hc.tx, "Announcement", "reactions", announcement, all).await?;
                json!({"symbol": mine, "counts": counts})
            }
            "audience_check" => {
                let (audience, people) = audience_of(hc.kernel, hc.ctx, hc.tx, doc).await?;
                let n = match people {
                    Some(p) => p.len() as i64,
                    None => {
                        sqlx::query_scalar("select count(*) from app_user where tenant_id = $1 and is_active and kind = 'member'")
                            .bind(hc.ctx.tenant)
                            .fetch_one(&mut **hc.tx)
                            .await?
                    }
                };
                json!({"audience": audience, "people": n})
            }
            "archive" => {
                if status != "Published" {
                    return Err(Error::invalid("only a published announcement is archived"));
                }
                let mut v = Doc::new();
                v.insert("status".into(), json!("Archived"));
                hc.kernel.set_values_tx(&sys(hc.ctx), hc.tx, "Announcement", announcement, v).await?;
                json!({"status": "Archived"})
            }
            "acknowledge" => {
                if status != "Published" || !b(doc, "needs_acknowledgement") {
                    return Err(Error::invalid("this announcement asks for no acknowledgement"));
                }
                let me = hc.ctx.email.trim().to_lowercase();
                if me.is_empty() {
                    return Err(Error::Forbidden("an acknowledgement is a person's".into()));
                }
                let had = rows(doc, "acknowledgements");
                if let Some(done) = had.iter().find(|a| s(a, "user_email").is_some_and(|e| e.eq_ignore_ascii_case(&me))) {
                    return Ok(Some(json!({"acknowledged_at": done.get("acknowledged_at"), "already": true})));
                }
                // The rows as they are, by their own fields, with this one after them.
                let keep = ["id", "user_email", "acknowledged_at"];
                let mut acks: Vec<Doc> = had.into_iter().map(|a| a.into_iter().filter(|(k, _)| keep.contains(&k.as_str())).collect()).collect();
                let at = json!(Utc::now().to_rfc3339());
                acks.push(Doc::from_iter([("user_email".to_string(), json!(me)), ("acknowledged_at".to_string(), at.clone())]));
                hc.kernel.set_child_rows_tx(&sys(hc.ctx), hc.tx, "Announcement", "acknowledgements", announcement, acks).await?;
                json!({"acknowledged_at": at, "already": false})
            }
            _ => return Ok(None),
        };
        Ok(Some(out))
    }
}

/// The time a draft is scheduled for.
fn publish_at(doc: &Doc) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s(doc, "publish_at")?).ok().map(|t| t.with_timezone(&Utc))
}

/// Who an announcement goes to, the one place that decides: its name (the `audience` field's) and the lower-case
/// addresses of the people, `None` for everyone. A space must be active; a members-only space is its owner and
/// members; with no space, the audience rules are every role and group they name, held at once.
pub(crate) async fn audience_of(k: &Kernel, ctx: &Ctx, tx: &mut Tx, doc: &Doc) -> Result<(&'static str, Option<Vec<String>>)> {
    if let Some(space) = id(doc, "space") {
        let space = k.get_tx(&sys(ctx), tx, "IntranetSpace", space, false).await?;
        if !b(&space, "active") {
            return Err(Error::field("space", "is not active"));
        }
        if s(&space, "visibility") != Some("Members") {
            return Ok(("Everyone", None));
        }
        let mut people: Vec<String> = Vec::new();
        let members = rows(&space, "members");
        let named = s(&space, "owner").into_iter().chain(members.iter().filter_map(|m| s(m, "user_email")));
        for p in named.map(|p| p.trim().to_lowercase()) {
            if !p.is_empty() && !people.contains(&p) {
                people.push(p);
            }
        }
        return Ok(("Space members", Some(people)));
    }
    let rules: Vec<(String, String)> =
        rows(doc, "audience_rules").iter().filter_map(|r| Some((s(r, "kind")?.to_string(), s(r, "value")?.trim().to_string()))).collect();
    if rules.is_empty() {
        return Ok(("Everyone", None));
    }
    Ok(("Matching people", Some(matching(k, ctx, tx, &rules).await?)))
}

/// The active members of the workspace who meet every rule: a role or a group by its name, a department, a place or a
/// designation as People (HR) says (through its operation, when the connector is installed: else it is refused).
/// Portal people, guests and service accounts are never matched.
async fn matching(k: &Kernel, ctx: &Ctx, tx: &mut Tx, rules: &[(String, String)]) -> Result<Vec<String>> {
    let mut qb = sqlx::QueryBuilder::new("select lower(u.email::text) from app_user u where u.is_active and u.kind = 'member' and u.tenant_id = ");
    qb.push_bind(ctx.tenant);
    let mut hr = serde_json::Map::new();
    for (kind, value) in rules {
        match kind.as_str() {
            "Role" => {
                qb.push(" and exists (select 1 from user_role r where r.tenant_id = u.tenant_id and r.user_id = u.id and r.role = ")
                    .push_bind(value.clone())
                    .push(")");
            }
            "Group" => {
                qb.push(
                    " and exists (select 1 from scim_group_member m join scim_group g on g.tenant_id = m.tenant_id and g.id = m.group_id \
                     where m.tenant_id = u.tenant_id and m.user_id = u.id and g.display_name = ",
                )
                .push_bind(value.clone())
                .push(")");
            }
            other => {
                hr.insert(other.to_lowercase(), json!(value));
            }
        }
    }
    qb.push(" order by 1 limit ").push_bind(MOST_PEOPLE + 1);
    let mut people: Vec<String> = qb.build_query_scalar().fetch_all(&mut **tx).await?;
    if people.len() as i64 > MOST_PEOPLE {
        return Err(Error::invalid(format!("this audience is more than {MOST_PEOPLE} people: send it to everyone")));
    }
    if !hr.is_empty() {
        hr.insert("limit".into(), json!(5000));
        let found = crate::people::people(k, ctx, tx, Value::Object(hr), true).await?;
        let Some(found) = found else {
            return Err(Error::invalid("audiences by department, place or designation need the Intranet and People connector"));
        };
        let theirs: HashSet<String> = found.iter().filter_map(|p| p.get("user").and_then(Value::as_str).map(str::to_lowercase)).collect();
        people.retain(|p| theirs.contains(p));
    }
    Ok(people)
}

/// Publishes a draft (or a due scheduled one) to its audience, as `by`, at `at`, and tells those it goes to.
pub(crate) async fn publish_tx(k: &Kernel, ctx: &Ctx, tx: &mut Tx, doc: &Doc, announcement: Uuid, by: &str, at: DateTime<Utc>) -> Result<Value> {
    let (audience, people) = audience_of(k, ctx, tx, doc).await?;
    if audience == "Matching people" && people.as_ref().is_some_and(Vec::is_empty) {
        return Err(Error::invalid("nobody matches these audience rules"));
    }
    let recipients = people.clone().unwrap_or_default();
    let sysctx = sys(ctx);
    let mut v = Doc::new();
    v.insert("status".into(), json!("Published"));
    v.insert("audience".into(), json!(audience));
    v.insert("published_by".into(), json!(by));
    v.insert("published_at".into(), json!(at.to_rfc3339()));
    v.insert("audience_checked_at".into(), json!(at.to_rfc3339()));
    k.set_values_tx(&sysctx, tx, "Announcement", announcement, v).await?;
    let new_rows: Vec<Doc> = recipients.iter().map(|e| Doc::from_iter([("user_email".to_string(), json!(e))])).collect();
    k.set_child_rows_tx(&sysctx, tx, "Announcement", "recipients", announcement, new_rows).await?;
    let told = tell(k, ctx, tx, people.as_deref(), s(doc, "title").unwrap_or_default(), announcement).await?;
    Ok(json!({"status": "Published", "audience": audience, "recipients": recipients.len(), "told": told}))
}

/// Notifications for the active members an announcement goes to (those with these addresses, or everyone) who may
/// open it, each as they chose to receive them. Returns how many were told: not those who turned the kind off.
// ponytail: each person's rights are loaded and the record opened as them, in this transaction (the platform's own
// check for who may be told of a comment); a list of readers kept in SQL if a workspace has tens of thousands.
async fn tell(k: &Kernel, ctx: &Ctx, tx: &mut Tx, only: Option<&[String]>, title: &str, announcement: Uuid) -> Result<usize> {
    let tenant = ctx.tenant;
    let users: Vec<Uuid> = match only {
        Some(emails) => {
            sqlx::query_scalar("select id from app_user where tenant_id = $1 and is_active and kind = 'member' and lower(email::text) = any($2) order by id")
                .bind(tenant)
                .bind(emails)
                .fetch_all(&mut **tx)
                .await?
        }
        None => {
            sqlx::query_scalar("select id from app_user where tenant_id = $1 and is_active and kind = 'member' order by id")
                .bind(tenant)
                .fetch_all(&mut **tx)
                .await?
        }
    };
    let mut told = 0;
    for user in users {
        let Ok(person) = k.load_ctx(tenant, user, None, ctx.request_id.clone()).await else { continue };
        if k.get_tx(&person, tx, "Announcement", announcement, false).await.is_err() {
            continue;
        }
        if notify::send_kind(tx, tenant, user, KIND, "digest", title, None, Some("Announcement"), Some(announcement)).await?.is_some() {
            told += 1;
        }
    }
    Ok(told)
}

/// Keeps a published, targeted announcement's recipients as the audience is now (`doc` is locked in `tx`): people
/// who match and were not recipients are added and told; people who no longer match are removed, not told. A space
/// that is gone or inactive leaves the recipients as they are. Returns how many were added.
pub(crate) async fn refresh(k: &Kernel, ctx: &Ctx, tx: &mut Tx, doc: &Doc) -> Result<usize> {
    let announcement = id(doc, "id").ok_or_else(|| Error::internal("an announcement without an id"))?;
    let audience = s(doc, "audience").unwrap_or("Everyone");
    if s(doc, "status") != Some("Published") || (audience == "Everyone" && id(doc, "space").is_none()) {
        return Ok(0);
    }
    let (name, people) = match audience_of(k, ctx, tx, doc).await {
        Ok(x) => x,
        Err(Error::Invalid(_) | Error::Validation(_) | Error::NotFound(_)) => return Ok(0),
        Err(e) => return Err(e),
    };
    let sysctx = sys(ctx);
    let mut v = Doc::new();
    v.insert("audience_checked_at".into(), json!(Utc::now().to_rfc3339()));
    let Some(people) = people else {
        // The space became open to everyone: nobody is left out.
        if audience != "Everyone" {
            v.insert("audience".into(), json!("Everyone"));
            k.set_child_rows_tx(&sysctx, tx, "Announcement", "recipients", announcement, vec![]).await?;
        }
        k.set_values_tx(&sysctx, tx, "Announcement", announcement, v).await?;
        return Ok(0);
    };
    let had = rows(doc, "recipients");
    let had_emails: HashSet<String> = had.iter().filter_map(|r| s(r, "user_email").map(str::to_lowercase)).collect();
    let now: HashSet<&String> = people.iter().collect();
    let added: Vec<String> = people.iter().filter(|p| !had_emails.contains(*p)).cloned().collect();
    let removed = had_emails.iter().any(|e| !now.contains(e));
    if !added.is_empty() || removed || name != audience {
        let mut keep: Vec<Doc> = had
            .iter()
            .filter(|r| s(r, "user_email").is_some_and(|e| now.contains(&e.to_lowercase())))
            .map(|r| r.iter().filter(|(f, _)| ["id", "user_email"].contains(&f.as_str())).map(|(f, x)| (f.clone(), x.clone())).collect())
            .collect();
        keep.extend(added.iter().map(|e| Doc::from_iter([("user_email".to_string(), json!(e))])));
        k.set_child_rows_tx(&sysctx, tx, "Announcement", "recipients", announcement, keep).await?;
        v.insert("audience".into(), json!(name));
    }
    k.set_values_tx(&sysctx, tx, "Announcement", announcement, v).await?;
    if !added.is_empty() {
        tell(k, ctx, tx, Some(&added), s(doc, "title").unwrap_or_default(), announcement).await?;
    }
    Ok(added.len())
}

/// Archives the published announcements whose last day has passed in the workspace's time zone.
pub(crate) async fn archive_expired(k: &Kernel, ctx: &Ctx, tx: &mut Tx) -> Result<usize> {
    let due: Vec<Uuid> = sqlx::query_scalar("select id from e_announcement where tenant_id = $1 and status = 'Published' and expires_on < $2 order by id")
        .bind(ctx.tenant)
        .bind(ctx.today())
        .fetch_all(&mut **tx)
        .await?;
    for announcement in &due {
        let mut v = Doc::new();
        v.insert("status".into(), json!("Archived"));
        k.set_values_tx(&sys(ctx), tx, "Announcement", *announcement, v).await?;
    }
    Ok(due.len())
}

/// Publishes the scheduled announcements whose time has come at `at`, each once in a transaction of its own under its
/// row lock: one that is no longer scheduled (another upkeep got it, or it was unscheduled) is left. One that cannot
/// be published (its space was switched off) goes back to a draft with the reason, and its scheduler is told.
/// The first error that is not a refusal is returned after the rest were tried; the next round tries that one again.
pub(crate) async fn publish_due(k: &Kernel, ctx: &Ctx, at: DateTime<Utc>) -> Result<usize> {
    let ids: Vec<Uuid> = {
        let mut tx = k.db.tenant_tx(ctx.tenant).await?;
        let ids = sqlx::query_scalar(
            "select id from e_announcement where tenant_id = $1 and status = 'Scheduled' and publish_at <= $2 order by publish_at, id limit $3",
        )
        .bind(ctx.tenant)
        .bind(at)
        .bind(DUE_PER_ROUND)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        ids
    };
    let (mut published, mut first) = (0, None);
    for announcement in ids {
        match with_retry(|| publish_one(k, ctx, announcement, at)).await {
            Ok(done) => published += usize::from(done),
            Err(e) => {
                // The next round tries this one again.
                first.get_or_insert(e);
            }
        }
    }
    match first {
        Some(e) => Err(e),
        None => Ok(published),
    }
}

async fn publish_one(k: &Kernel, ctx: &Ctx, announcement: Uuid, at: DateTime<Utc>) -> Result<bool> {
    let mut tx = k.db.tenant_tx(ctx.tenant).await?;
    let doc = k.get_tx(&sys(ctx), &mut tx, "Announcement", announcement, true).await?;
    if s(&doc, "status") != Some("Scheduled") || publish_at(&doc).is_none_or(|t| t > at) {
        tx.commit().await?;
        return Ok(false);
    }
    let by = s(&doc, "scheduled_by").unwrap_or_default().to_string();
    match publish_tx(k, ctx, &mut tx, &doc, announcement, &by, at).await {
        Ok(_) => {
            tx.commit().await?;
            Ok(true)
        }
        Err(e @ (Error::Invalid(_) | Error::Validation(_) | Error::NotFound(_))) => {
            // Nothing was written before the refusal: send it back with the reason.
            let note: String = refusal_text(&e).chars().take(300).collect();
            let mut v = Doc::new();
            v.insert("status".into(), json!("Draft"));
            v.insert("schedule_note".into(), json!(note));
            k.set_values_tx(&sys(ctx), &mut tx, "Announcement", announcement, v).await?;
            let who: Option<Uuid> = sqlx::query_scalar("select id from app_user where tenant_id = $1 and is_active and lower(email::text) = $2")
                .bind(ctx.tenant)
                .bind(&by)
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(user) = who {
                notify::send_kind(
                    &mut tx,
                    ctx.tenant,
                    user,
                    KIND,
                    "inapp",
                    s(&doc, "title").unwrap_or_default(),
                    Some(&note),
                    Some("Announcement"),
                    Some(announcement),
                )
                .await?;
            }
            tx.commit().await?;
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// What a refusal says, for a person.
fn refusal_text(e: &Error) -> String {
    match e {
        Error::Validation(fields) => fields.iter().map(|f| format!("{}: {}", f.field, f.message)).collect::<Vec<_>>().join("; "),
        other => other.to_string(),
    }
}

/// Brings the recipients of live targeted announcements up to date, the ones checked longest ago first.
pub(crate) async fn refresh_live(k: &Kernel, ctx: &Ctx) -> Result<()> {
    // ponytail: 200 a round, oldest check first; a workspace with thousands of live targeted announcements waits
    // several rounds. Raise the limit or add a per-rule cache if that is ever measured.
    let ids: Vec<Uuid> = {
        let mut tx = k.db.tenant_tx(ctx.tenant).await?;
        let ids = sqlx::query_scalar(
            "select id from e_announcement where tenant_id = $1 and status = 'Published' and audience in ('Space members', 'Matching people') \
             order by audience_checked_at nulls first, id limit $2",
        )
        .bind(ctx.tenant)
        .bind(REFRESHED_PER_ROUND)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        ids
    };
    let mut first = None;
    for announcement in ids {
        let one = with_retry(|| async {
            let mut tx = k.db.tenant_tx(ctx.tenant).await?;
            let doc = k.get_tx(&sys(ctx), &mut tx, "Announcement", announcement, true).await?;
            refresh(k, ctx, &mut tx, &doc).await?;
            tx.commit().await?;
            Ok(())
        })
        .await;
        if let Err(e) = one {
            // The next round tries this one again.
            first.get_or_insert(e);
        }
    }
    first.map_or(Ok(()), Err)
}
