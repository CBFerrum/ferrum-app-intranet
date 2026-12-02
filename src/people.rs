//! The people of the workspace as People (HR) offers them, asked through its operation and never read from its tables
//! (the package `intranet_people`, present only where both apps are installed). The caller's own context makes the
//! call, so what comes back is what that person may be told.

use crate::keys;
use ferrum_domain::util::{id, sys};
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::{Ctx, Error, Kernel, Result, Tx};
use serde_json::{Value, json};
use std::collections::HashSet;

/// The operation of People this calls, the only place it is named.
const PEOPLE: &str = "hr.company.people";
/// The package this connector ships as.
pub(crate) const PACKAGE: &str = "intranet_people";
/// Most companies asked, and most people one request returns.
const MOST_COMPANIES: u32 = 20;
pub(crate) const MOST: usize = 500;

/// Whether the connector is installed in the caller's workspace.
pub(crate) fn available(ctx: &Ctx) -> bool {
    ctx.schema.packages.iter().any(|p| p == PACKAGE)
}

/// People matching `filter` (`department`, `branch`, `designation`, `q`, `limit`), from every company of the workspace,
/// each once; `None` when the connector is not installed. `as_system`: the audience rules ask as the system (they need
/// the sign-in address People gives only to a caller who reads it on every employee, and show it to no one); the
/// directory asks as the person, so People's own rule on who may call decides. A refusal by People comes back as it
/// came (forbidden stays forbidden).
pub(crate) async fn people(k: &Kernel, ctx: &Ctx, tx: &mut Tx, filter: Value, as_system: bool) -> Result<Option<Vec<Value>>> {
    if !available(ctx) {
        return Ok(None);
    }
    let handle = keys::handle(k)?;
    let asker = if as_system { sys(ctx) } else { ctx.clone() };
    let companies = k.find_tx(&sys(ctx), tx, "Company", &[], Some("created_at asc"), MOST_COMPANIES).await?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for company in companies {
        let Some(company) = id(&company, "id") else { continue };
        let inv = Invocation::new(PEOPLE, json!({"id": company, "params": filter}));
        let answer = k.call_tx(&handle, &asker, tx, &inv).await.map_err(|e| match e {
            Error::Forbidden(_) => e,
            other => Error::Unavailable(format!("People did not answer: {other}")),
        })?;
        for p in answer.result.get("people").and_then(Value::as_array).cloned().unwrap_or_default() {
            if p.get("employee").and_then(Value::as_str).is_some_and(|e| seen.insert(e.to_string())) {
                out.push(p);
            }
        }
    }
    Ok(Some(out))
}
