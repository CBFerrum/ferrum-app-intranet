//! What people do in a space: join an open one, leave, write in it, and remove what was written.
//!
//! These are the space's actions (`IntranetSpace.join`, `leave`, `post`, `remove_post`): the right to each is checked
//! here against the space as it is now, because a member has no write right on the space or on its posts. A post is
//! written only by the `post` action (the record's own hook refuses anyone else), and removed posts stay, with who
//! removed them and why.

use ferrum_domain::util::{elevated, id, rows, s, sys};
use ferrum_kernel::{Ctx, Doc, Error, HookCtx, Result, notify};
use serde_json::{Value, json};
use uuid::Uuid;

/// The kind of a post's notification (`app.yaml`, `shell.notification`).
const POST_KIND: &str = "intranet.post";

/// Most people told of one post; a space larger than this is a broadcast, which an announcement is for.
const MOST_TOLD: usize = 2000;

/// Where a person stands in a space.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    Owner,
    Editor,
    Member,
    None,
}

/// The owner, a member with role Editor, a plain member, or nobody (by lower-case address).
pub(crate) fn in_space(space: &Doc, email: &str) -> Role {
    if email.is_empty() {
        return Role::None;
    }
    if s(space, "owner").is_some_and(|o| o.trim().eq_ignore_ascii_case(email)) {
        return Role::Owner;
    }
    match rows(space, "members").iter().find(|m| s(m, "user_email").is_some_and(|e| e.trim().eq_ignore_ascii_case(email))) {
        Some(m) if s(m, "member_role") == Some("Editor") => Role::Editor,
        Some(_) => Role::Member,
        None => Role::None,
    }
}

/// Whether the person may remove other people's posts in a space where they have `role`: its owner and editors, and
/// the workspace's Intranet Editors.
pub(crate) fn may_moderate(user: &Ctx, role: Role) -> bool {
    matches!(role, Role::Owner | Role::Editor) || user.has_role("Intranet Editor")
}

/// What an action was given under `name`, or nothing.
fn param<'a>(params: &'a Value, name: &str) -> &'a str {
    params.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// A post's text: trimmed, 1 to 10000 characters, no control characters but newline and tab.
fn clean(text: &str, field: &str, most: usize) -> Result<String> {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > most {
        return Err(Error::field(field, format!("write 1 to {most} characters")));
    }
    if t.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(Error::field(field, "has characters that cannot be shown"));
    }
    Ok(t.to_string())
}

/// The space's actions. `None` when `name` is not one of them.
pub(crate) async fn action(hc: &mut HookCtx<'_>, name: &str, doc: &Doc, params: &Value) -> Result<Option<Value>> {
    let space = id(doc, "id").ok_or_else(|| Error::internal("a space without an id"))?;
    let me = hc.ctx.email.trim().to_lowercase();
    if me.is_empty() {
        return Err(Error::Forbidden("this is a person's".into()));
    }
    let role = in_space(doc, &me);
    // The members as they are, by their own fields.
    let keep = ["id", "user_email", "member_role"];
    let members = || -> Vec<Doc> { rows(doc, "members").into_iter().map(|m| m.into_iter().filter(|(k, _)| keep.contains(&k.as_str())).collect()).collect() };
    let out = match name {
        "join" => {
            if s(doc, "visibility") != Some("Everyone") {
                return Err(Error::invalid("a members-only space is not joined: its owner adds you"));
            }
            if role == Role::None {
                let mut all = members();
                all.push(Doc::from_iter([("user_email".to_string(), json!(me)), ("member_role".to_string(), json!("Member"))]));
                hc.kernel.set_child_rows_tx(&sys(hc.ctx), hc.tx, "IntranetSpace", "members", space, all).await?;
            }
            json!({"member": true})
        }
        "leave" => {
            if role == Role::Owner {
                return Err(Error::invalid("the owner keeps the space: hand it over first"));
            }
            if role != Role::None {
                let rest: Vec<Doc> = members().into_iter().filter(|m| !s(m, "user_email").is_some_and(|e| e.eq_ignore_ascii_case(&me))).collect();
                hc.kernel.set_child_rows_tx(&sys(hc.ctx), hc.tx, "IntranetSpace", "members", space, rest).await?;
                // What was announced to its people is no longer theirs to read.
                crate::spaces::refresh_announcements(hc, space).await?;
            }
            json!({"member": false})
        }
        "post" => {
            let may = match role {
                Role::Owner | Role::Editor => true,
                Role::Member => doc.get("members_post").and_then(Value::as_bool).unwrap_or(true),
                Role::None => false,
            };
            if !may {
                return Err(Error::Forbidden(if role == Role::None && s(doc, "visibility") == Some("Everyone") {
                    "join the space to post in it".into()
                } else {
                    "you may not write in this space".into()
                }));
            }
            let body = clean(param(params, "body"), "body", 10000)?;
            let post = hc
                .kernel
                .insert_tx(
                    &elevated(hc.ctx),
                    hc.tx,
                    "SpacePost",
                    Doc::from_iter([
                        ("space".to_string(), json!(space.to_string())),
                        ("body".to_string(), json!(body)),
                        ("author".to_string(), json!(me)),
                        ("author_name".to_string(), json!(hc.ctx.full_name)),
                        ("posted_at".to_string(), json!(chrono::Utc::now().to_rfc3339())),
                    ]),
                )
                .await?;
            let told = tell(hc, doc, &me, &body, space).await?;
            json!({"post": post.get("id"), "told": told})
        }
        "remove_post" => {
            let post: Uuid = param(params, "post").trim().parse().map_err(|_| Error::field("post", "is not a post's id"))?;
            let reason = clean(param(params, "reason"), "reason", 1000)?;
            let sysctx = sys(hc.ctx);
            let found = hc.kernel.get_tx(&sysctx, hc.tx, "SpacePost", post, true).await.ok().filter(|p| id(p, "space") == Some(space));
            let Some(found) = found else { return Err(Error::field("post", "is not a post of this space")) };
            let mine = s(&found, "author").is_some_and(|a| a.eq_ignore_ascii_case(&me));
            if !(mine || may_moderate(hc.ctx, role)) {
                return Err(Error::Forbidden("only its author, the space's owner or editors may remove a post".into()));
            }
            if found.get("removed").and_then(Value::as_bool) != Some(true) {
                let mut v = Doc::new();
                v.insert("removed".into(), json!(true));
                v.insert("removed_by".into(), json!(me));
                v.insert("removed_reason".into(), json!(reason));
                hc.kernel.set_values_tx(&sysctx, hc.tx, "SpacePost", post, v).await?;
            }
            json!({"removed": true})
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

/// Notifies the owner and members of the space but the author, active members of the workspace only.
async fn tell(hc: &mut HookCtx<'_>, space: &Doc, author: &str, body: &str, id: Uuid) -> Result<usize> {
    let mut people: Vec<String> = s(space, "owner").into_iter().map(|o| o.trim().to_lowercase()).collect();
    people.extend(rows(space, "members").iter().filter_map(|m| s(m, "user_email").map(|e| e.trim().to_lowercase())));
    people.retain(|p| !p.is_empty() && p != author);
    people.sort();
    people.dedup();
    if people.len() > MOST_TOLD {
        return Ok(0);
    }
    let users: Vec<Uuid> =
        sqlx::query_scalar("select id from app_user where tenant_id = $1 and is_active and kind = 'member' and lower(email::text) = any($2) order by id")
            .bind(hc.ctx.tenant)
            .bind(&people)
            .fetch_all(&mut **hc.tx)
            .await?;
    let name = s(space, "space_name").unwrap_or_default();
    let text: String = body.chars().take(200).collect();
    let mut told = 0;
    for user in users {
        if notify::send_kind(hc.tx, hc.ctx.tenant, user, POST_KIND, "inapp", name, Some(&text), Some("IntranetSpace"), Some(id)).await?.is_some() {
            told += 1;
        }
    }
    Ok(told)
}
