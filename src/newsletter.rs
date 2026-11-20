//! A newsletter: chosen announcements for everyone, sent to colleagues by email through Campaigns, which keeps who
//! unsubscribed (the package `intranet_campaigns`, present only where both apps are installed).
//!
//! Sending hands Campaigns the composed mail in batches, inside the action's own transaction and each call keyed, so a
//! retry sends nothing twice and a refusal leaves a draft. Nothing outside the system is called here: Campaigns queues
//! the mail and sends it after the commit, with its own unsubscribe link.

use crate::announcements::audience_of;
use crate::keys;
use async_trait::async_trait;
use chrono::Utc;
use ferrum_domain::util::{id, rows, s, sys};
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::notify::Audience;
use ferrum_kernel::{Doc, DocHook, Error, FieldError, HookCtx, Result};
use serde_json::{Value, json};
use std::collections::HashSet;

/// The operation of Campaigns this calls, the only place it is named.
const SEND_ISSUE: &str = "campaigns.marketing_topic.send_issue";
/// The package this connector ships as.
pub(crate) const PACKAGE: &str = "intranet_campaigns";

/// Addresses in one call (Campaigns' limit), and calls in one newsletter.
const BATCH: usize = 5000;
const MOST_BATCHES: usize = 20;
const MOST_ITEMS: usize = 30;
/// How much of an announcement's text goes in the mail.
const EXCERPT: usize = 300;

pub struct NewsletterHook;

/// The first `most` characters of `text`, cut at a word, with an ellipsis when something was left.
fn excerpt(text: &str, most: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= most {
        return text.to_string();
    }
    let cut: String = text.chars().take(most).collect();
    let cut = cut.rsplit_once(char::is_whitespace).map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end())
}

#[async_trait]
impl DocHook for NewsletterHook {
    fn name(&self) -> &'static str {
        "intranet.newsletter"
    }

    async fn validate(&self, hc: &mut HookCtx<'_>, doc: &Doc) -> Result<()> {
        let mut errors = Vec::new();
        let items = rows(doc, "items");
        if items.is_empty() || items.len() > MOST_ITEMS {
            errors.push(FieldError::new("items", format!("choose 1 to {MOST_ITEMS} announcements")));
        }
        if id(doc, "space").is_some() && !rows(doc, "audience_rules").is_empty() {
            errors.push(FieldError::new("audience_rules", "Choose a space or audience rules, not both"));
        }
        let mut seen = HashSet::new();
        for (i, item) in items.iter().enumerate() {
            let Some(a) = id(item, "announcement") else { continue };
            if !seen.insert(a) {
                errors.push(FieldError::new("announcement", "is in this newsletter already").in_row("items", i));
            } else if !for_everyone(hc, a).await {
                errors.push(FieldError::new("announcement", "only announcements for everyone go in a newsletter").in_row("items", i));
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(Error::Validation(errors)) }
    }

    async fn validate_change(&self, hc: &mut HookCtx<'_>, old: Option<&Doc>, _doc: &Doc) -> Result<()> {
        // Once sent it stays as it was: only the system writes to it.
        if old.is_some_and(|o| s(o, "status") == Some("Sent")) && !hc.ctx.is_system {
            return Err(Error::invalid("a sent newsletter stays as it was sent"));
        }
        Ok(())
    }

    async fn action(&self, hc: &mut HookCtx<'_>, name: &str, doc: &Doc, _params: &Value) -> Result<Option<Value>> {
        if name != "send" {
            return Ok(None);
        }
        let newsletter = id(doc, "id").ok_or_else(|| Error::internal("a newsletter without an id"))?;
        if s(doc, "status") != Some("Draft") {
            return Err(Error::invalid("this newsletter was sent already"));
        }
        let topic = id(doc, "topic").ok_or_else(|| Error::field("topic", "choose the Campaigns topic it is sent under"))?;
        // Who: the audience as an announcement's would be, or every active member of the workspace.
        let people: Vec<String> = match audience_of(hc.kernel, hc.ctx, hc.tx, doc).await?.1 {
            Some(p) => p,
            None => {
                sqlx::query_scalar("select lower(email::text) from app_user where tenant_id = $1 and is_active and kind = 'member' order by 1")
                    .bind(hc.ctx.tenant)
                    .fetch_all(&mut **hc.tx)
                    .await?
            }
        };
        if people.is_empty() {
            return Err(Error::invalid("nobody would receive it"));
        }
        if people.len() > BATCH * MOST_BATCHES {
            return Err(Error::invalid(format!("{} people is more than a newsletter goes to ({})", people.len(), BATCH * MOST_BATCHES)));
        }
        // Each item again, as it is now.
        let mut body = s(doc, "intro").unwrap_or_default().trim().to_string();
        for (i, item) in rows(doc, "items").iter().enumerate() {
            let a = id(item, "announcement").ok_or_else(|| Error::internal("an item without an announcement"))?;
            let ann = hc
                .kernel
                .get_tx(&sys(hc.ctx), hc.tx, "Announcement", a, false)
                .await
                .map_err(|_| Error::field("items", format!("item {} is no longer there", i + 1)))?;
            if s(&ann, "status") != Some("Published") || s(&ann, "audience") != Some("Everyone") {
                return Err(Error::field("items", format!("“{}” is no longer published for everyone", s(&ann, "title").unwrap_or_default())));
            }
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(s(&ann, "title").unwrap_or_default());
            body.push_str("\n\n");
            body.push_str(&excerpt(s(&ann, "body").unwrap_or_default(), EXCERPT));
            if let Some(link) = hc.kernel.person_link(hc.ctx.tenant, Audience::Staff, &format!("/intranet/e/Announcement/{a}")).await {
                body.push_str("\n\n");
                body.push_str(&link);
            }
        }
        let handle = keys::handle(hc.kernel)?;
        let (mut accepted, mut skipped) = (0i64, 0i64);
        for (n, batch) in people.chunks(BATCH).enumerate() {
            let params = json!({"reference": format!("intranet:{newsletter}:{n}"), "subject": s(doc, "title").unwrap_or_default(), "body": body, "recipients": batch.join("\n")});
            let inv = Invocation::new(SEND_ISSUE, json!({"id": topic, "params": params})).key(format!("newsletter:{newsletter}:{n}"));
            let done = hc.kernel.call_tx(&handle, hc.ctx, hc.tx, &inv).await?;
            accepted += done.result.get("accepted").and_then(Value::as_i64).unwrap_or(0);
            skipped += done.result.get("skipped").and_then(Value::as_i64).unwrap_or(0);
        }
        let mut v = Doc::new();
        v.insert("status".into(), json!("Sent"));
        v.insert("sent_at".into(), json!(Utc::now().to_rfc3339()));
        v.insert("sent_by".into(), json!(hc.ctx.email.to_lowercase()));
        v.insert("accepted".into(), json!(accepted));
        v.insert("skipped".into(), json!(skipped));
        hc.kernel.set_values_tx(&sys(hc.ctx), hc.tx, "Newsletter", newsletter, v).await?;
        Ok(Some(json!({"status": "Sent", "accepted": accepted, "skipped": skipped})))
    }
}

/// Whether an announcement is published and for everyone.
async fn for_everyone(hc: &mut HookCtx<'_>, announcement: uuid::Uuid) -> bool {
    match hc.kernel.get_tx(&sys(hc.ctx), hc.tx, "Announcement", announcement, false).await {
        Ok(a) => s(&a, "status") == Some("Published") && s(&a, "audience") == Some("Everyone"),
        Err(_) => false,
    }
}
