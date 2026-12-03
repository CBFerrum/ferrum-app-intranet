//! Spaces: whoever makes one keeps it unless another owner is given; members are kept once each,
//! by their address in lower case; links are web addresses or this workspace's own pages (never a
//! script, nor an address another site could be given through); its pages folder is a Drive
//! folder's id.

use async_trait::async_trait;
use ferrum_domain::util::{b, id, rows, s, sys};
use ferrum_kernel::{Doc, DocHook, Error, FieldError, HookCtx, Result};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

/// Whether a link may be shown: `https://` or `http://` to another site, or a path of this
/// workspace (`/docs/...`), with nothing that could carry a second meaning.
pub(crate) fn link_ok(url: &str) -> bool {
    let plain = !url.is_empty() && !url.chars().any(|c| c.is_whitespace() || c.is_control());
    plain && (url.starts_with("https://") || url.starts_with("http://") || (url.starts_with('/') && !url.starts_with("//")))
}

pub struct SpaceHook;

#[async_trait]
impl DocHook for SpaceHook {
    fn name(&self) -> &'static str {
        "intranet.space"
    }

    fn fills(&self) -> &'static [&'static str] {
        &["owner"]
    }

    async fn before_validate(&self, hc: &mut HookCtx<'_>, doc: &mut Doc) -> Result<()> {
        let owner = s(doc, "owner").map(str::to_string).unwrap_or_else(|| hc.ctx.email.clone());
        if !owner.is_empty() {
            doc.insert("owner".into(), json!(owner.trim().to_lowercase()));
        }
        let mut seen = HashSet::new();
        let members: Vec<Value> = rows(doc, "members")
            .into_iter()
            .filter_map(|mut m| {
                let email = s(&m, "user_email")?.trim().to_lowercase();
                if !seen.insert(email.clone()) {
                    return None;
                }
                m.insert("user_email".into(), json!(email));
                Some(Value::Object(m))
            })
            .collect();
        if doc.contains_key("members") {
            doc.insert("members".into(), Value::Array(members));
        }
        Ok(())
    }

    /// When who is in a space changes (its owner, its members, or whether it is open to everyone), the announcements
    /// published to it follow at once, in this transaction: people who joined gain them, people who left lose them.
    // ponytail: at most 500 announcements of a space here; the upkeep carries on with any more.
    async fn after_save(&self, hc: &mut HookCtx<'_>, doc: &Doc, old: Option<&Doc>) -> Result<()> {
        let Some(old) = old else { return Ok(()) };
        let people = |d: &Doc| -> Vec<String> { rows(d, "members").iter().filter_map(|m| s(m, "user_email").map(str::to_lowercase)).collect() };
        if s(old, "owner") == s(doc, "owner")
            && s(old, "visibility") == s(doc, "visibility")
            && people(old) == people(doc)
            && b(old, "active") == b(doc, "active")
        {
            return Ok(());
        }
        let Some(space) = id(doc, "id") else { return Ok(()) };
        refresh_announcements(hc, space).await
    }

    async fn action(&self, hc: &mut HookCtx<'_>, name: &str, doc: &Doc, params: &Value) -> Result<Option<Value>> {
        crate::community::action(hc, name, doc, params).await
    }

    async fn validate(&self, _hc: &mut HookCtx<'_>, doc: &Doc) -> Result<()> {
        let mut errors = Vec::new();
        for (i, link) in rows(doc, "links").iter().enumerate() {
            if !link_ok(s(link, "url").unwrap_or_default()) {
                errors.push(FieldError::new("url", "must be a web address (https://…) or a page of this workspace (/…)").in_row("links", i));
            }
        }
        if s(doc, "pages_folder").is_some_and(|f| f.parse::<Uuid>().is_err()) {
            errors.push(FieldError::new("pages_folder", "must be a Drive folder's id"));
        }
        if errors.is_empty() { Ok(()) } else { Err(Error::Validation(errors)) }
    }
}

/// Brings the recipients of the announcements published to a space up to date with who is in it now, in `hc`'s
/// transaction.
pub(crate) async fn refresh_announcements(hc: &mut HookCtx<'_>, space: Uuid) -> Result<()> {
    let announcements: Vec<Uuid> =
        sqlx::query_scalar("select id from e_announcement where tenant_id = $1 and space = $2 and status = 'Published' order by id limit 500")
            .bind(hc.ctx.tenant)
            .bind(space)
            .fetch_all(&mut **hc.tx)
            .await?;
    for a in announcements {
        let announcement = hc.kernel.get_tx(&sys(hc.ctx), hc.tx, "Announcement", a, true).await?;
        crate::announcements::refresh(hc.kernel, hc.ctx, hc.tx, &announcement).await?;
    }
    Ok(())
}

/// A post is written by the space's Post action alone: the record refuses anyone else.
pub struct PostHook;

#[async_trait]
impl DocHook for PostHook {
    fn name(&self) -> &'static str {
        "intranet.post"
    }

    async fn validate(&self, hc: &mut HookCtx<'_>, _doc: &Doc) -> Result<()> {
        if hc.ctx.is_system { Ok(()) } else { Err(Error::Forbidden("posts are written with the space's Post action".into())) }
    }
}
