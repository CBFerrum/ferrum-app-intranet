//! The app's read routes for signed-in people (`GET /api/app/intranet/…`): what members wrote in their spaces.
//!
//! * `spaces/{id}/posts?before=&limit=`: a space's posts, newest first, for someone who may read the space.
//! * `feed?before=&limit=`: the posts of the spaces the reader owns or belongs to.
//!
//! Who may read is decided on every request by reading the space as the person; nothing is stored about who may.
//! A removed post's text goes only to those who may remove posts in its space.

use crate::community::{Role, in_space, may_moderate};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use ferrum_domain::util::s;
use ferrum_kernel::{Ctx, Doc, Error, Kernel, Result, Site, SiteRequest, SiteResponse};
use serde_json::{Value, json};
use uuid::Uuid;

const DEFAULT_PAGE: i64 = 20;
const MAX_PAGE: i64 = 50;

pub struct IntranetSite;

#[async_trait]
impl Site for IntranetSite {
    fn max_body(&self) -> usize {
        16 * 1024
    }

    async fn handle(&self, k: &Kernel, req: SiteRequest) -> Result<SiteResponse> {
        let Some(user) = &req.user else { return Err(Error::Unauthorized("sign in to read the intranet".into())) };
        if req.method != "GET" {
            return Err(Error::NotFound("route".into()));
        }
        let path: Vec<&str> = req.path.split('/').filter(|p| !p.is_empty()).collect();
        let before = match req.query.get("before").and_then(Value::as_str) {
            Some(b) => Some(DateTime::parse_from_rfc3339(b).map_err(|_| Error::field("before", "is not a time"))?.with_timezone(&Utc)),
            None => None,
        };
        let limit = match req.query.get("limit").and_then(Value::as_str) {
            Some(l) => l.parse::<i64>().ok().filter(|n| (1..=MAX_PAGE).contains(n)).ok_or_else(|| Error::field("limit", "is a number from 1 to 50"))?,
            None => DEFAULT_PAGE,
        };
        let body = match path.as_slice() {
            ["spaces", space, "posts"] => {
                let space: Uuid = space.parse().map_err(|_| Error::NotFound("space".into()))?;
                // As the person: someone who may not read the space is told it is not there.
                let doc = k.get(user, "IntranetSpace", space, false).await?;
                let (posts, next) = posts_of(k, user, &[(space, doc.clone())], before, limit, true).await?;
                let me = user.email.to_lowercase();
                let role = in_space(&doc, &me);
                json!({"posts": posts, "member": matches!(role, Role::Owner | Role::Editor | Role::Member), "can_post": can_post(&doc, role), "next": next})
            }
            ["feed"] => {
                let mut spaces = Vec::new();
                for id in my_spaces(k, user).await? {
                    // Each is still read as the person: a space they were removed from, or switched off, is left out.
                    if let Ok(doc) = k.get(user, "IntranetSpace", id, false).await.map(|d| (id, d))
                        && doc.1.get("active").and_then(Value::as_bool) != Some(false)
                    {
                        spaces.push(doc);
                    }
                }
                let (posts, next) = posts_of(k, user, &spaces, before, limit, false).await?;
                json!({"posts": posts, "next": next})
            }
            ["people"] => directory(k, user, &req).await?,
            _ => return Err(Error::NotFound("route".into())),
        };
        let mut r = SiteResponse::json(200, &body);
        r.headers.push(("cache-control".into(), "no-store".into()));
        Ok(r)
    }
}

/// Whether someone with `role` may write in the space: its owner and editors always, members when it lets them
/// (an empty value reads as ticked: spaces made before the setting existed).
pub(crate) fn can_post(space: &Doc, role: Role) -> bool {
    match role {
        Role::Owner | Role::Editor => true,
        Role::Member => space.get("members_post").and_then(Value::as_bool).unwrap_or(true),
        Role::None => false,
    }
}

/// The spaces the reader owns or is a member of, by address.
async fn my_spaces(k: &Kernel, user: &Ctx) -> Result<Vec<Uuid>> {
    let me = user.email.trim().to_lowercase();
    let mut tx = k.db.tenant_tx(user.tenant).await?;
    let ids = sqlx::query_scalar(
        "select s.id from e_intranet_space s where s.tenant_id = $1 and s.active and (lower(s.owner::text) = $2 or exists \
         (select 1 from e_intranet_space__members m where m.tenant_id = s.tenant_id and m.parent_id = s.id and lower(m.user_email) = $2)) order by s.id",
    )
    .bind(user.tenant)
    .bind(&me)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ids)
}

/// The newest posts of `spaces` (already read as the person), `limit` of them, before a time; with the time to ask
/// for the next page, if there is one.
// ponytail: paged by time alone, so posts made in the same microsecond at a page's edge could be skipped; a
// (time, id) cursor if that is ever seen.
async fn posts_of(
    k: &Kernel,
    user: &Ctx,
    spaces: &[(Uuid, Doc)],
    before: Option<DateTime<Utc>>,
    limit: i64,
    with_removed: bool,
) -> Result<(Vec<Value>, Option<String>)> {
    if spaces.is_empty() {
        return Ok((vec![], None));
    }
    let ids: Vec<Uuid> = spaces.iter().map(|(i, _)| *i).collect();
    let mut tx = k.db.tenant_tx(user.tenant).await?;
    let rows: Vec<(Uuid, Uuid, String, Option<String>, DateTime<Utc>, bool)> = sqlx::query_as(
        "select id, space, body, author_name, posted_at, removed from e_space_post where tenant_id = $1 and space = any($2) \
         and ($3::timestamptz is null or posted_at < $3) and ($5 or not removed) order by posted_at desc, id desc limit $4",
    )
    .bind(user.tenant)
    .bind(&ids)
    .bind(before)
    .bind(limit + 1)
    .bind(with_removed)
    .fetch_all(&mut *tx)
    .await?;
    // The author's address is a column of its own: asked for with the posts it belongs to.
    let authors: Vec<(Uuid, Option<String>)> = sqlx::query_as("select id, lower(author::text) from e_space_post where tenant_id = $1 and id = any($2)")
        .bind(user.tenant)
        .bind(rows.iter().map(|r| r.0).collect::<Vec<_>>())
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    let me = user.email.trim().to_lowercase();
    let more = rows.len() as i64 > limit;
    let mut out = Vec::new();
    let mut last = None;
    for (id, space, body, name, at, removed) in rows.into_iter().take(limit as usize) {
        let doc = &spaces.iter().find(|(i, _)| *i == space).ok_or_else(|| Error::internal("a post of a space not asked for"))?.1;
        let role = in_space(doc, &me);
        let author = authors.iter().find(|(i, _)| *i == id).and_then(|(_, a)| a.clone()).unwrap_or_default();
        let mine = !me.is_empty() && author == me;
        let moderator = may_moderate(user, role);
        let can_remove = mine || moderator;
        last = Some(at.to_rfc3339_opts(SecondsFormat::Micros, true));
        out.push(json!({
            "id": id,
            "space": {"id": space, "name": s(doc, "space_name")},
            "body": if removed && !moderator { Value::Null } else { json!(body) },
            "author_name": name,
            "posted_at": at.to_rfc3339_opts(SecondsFormat::Micros, true),
            "removed": removed,
            "mine": mine,
            "can_remove": can_remove && !removed,
        }));
    }
    Ok((out, if more { last } else { None }))
}

/// The directory: People's employees, for the workspace's members only. `available` is false where the connector is not
/// installed. The sign-in address of a person is never sent; the work address is.
async fn directory(k: &Kernel, user: &Ctx, req: &SiteRequest) -> Result<Value> {
    if user.outside {
        return Err(Error::Forbidden("the directory is for the workspace's members".into()));
    }
    if !crate::people::available(user) {
        return Ok(json!({"available": false, "people": [], "truncated": false}));
    }
    let text = |k: &str| req.query.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let q = text("q");
    if q.as_ref().is_some_and(|q| q.chars().count() > 100) {
        return Err(Error::field("q", "is at most 100 characters"));
    }
    let mut filter = serde_json::Map::new();
    for key in ["q", "department", "branch"] {
        if let Some(v) = text(key) {
            filter.insert(key.into(), json!(v));
        }
    }
    filter.insert("limit".into(), json!(crate::people::MOST + 1));
    let mut tx = k.db.tenant_tx(user.tenant).await?;
    let found = crate::people::people(k, user, &mut tx, Value::Object(filter), false).await;
    tx.commit().await?;
    // People's rule on who may ask decides: someone it does not let ask has no directory here.
    let mut found = match found {
        Err(Error::Forbidden(_)) => return Ok(json!({"available": false, "people": [], "truncated": false})),
        other => other?.unwrap_or_default(),
    };
    found.sort_by_key(|p| p.get("name").and_then(Value::as_str).unwrap_or_default().to_lowercase());
    let truncated = found.len() > crate::people::MOST;
    let shown: Vec<Value> = found
        .into_iter()
        .take(crate::people::MOST)
        .map(|p| json!({"name": p.get("name"), "designation": p.get("designation"), "department": p.get("department"), "branch": p.get("branch"), "manager": p.get("manager"), "email": p.get("email")}))
        .collect();
    Ok(json!({"available": true, "people": shown, "truncated": truncated}))
}
