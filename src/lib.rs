//! The company intranet (FERRUM-ECOSYSTEM-001): spaces for teams and topics, with who is in them,
//! their pages (a Drive folder, written in Docs) and their links; and announcements to everyone or
//! to a space's members, which stay as they were posted once published, are acknowledged once by
//! those they ask, and are archived after the day they expire.
//!
//! * `spaces`: who keeps a space and who is in it, and links that are web addresses or this
//!   workspace's pages, never scripts.
//! * `announcements`: publishing to an audience (a members-only space's members, told in the app),
//!   archiving, and acknowledgements.
//!
//! This app's own design; no code was copied (docs/PROVENANCE.md). Its hooks are registered per
//! entity, so a workspace without the `intranet` package never runs them.

mod announcements;
mod community;
mod keys;
mod newsletter;
mod people;
mod site;
mod spaces;

use ferrum_domain::reports::ReportSource;
use ferrum_kernel::{Ctx, HookRegistry, Kernel, Result};
use std::sync::Arc;
use uuid::Uuid;

include!(concat!(env!("OUT_DIR"), "/packages.rs"));
include!(concat!(env!("OUT_DIR"), "/ui.rs"));

/// This app's manifest (`app.yaml`).
pub const MANIFEST: &str = include_str!("../app.yaml");

/// This app's metadata packages, embedded at build time.
pub fn packages() -> std::result::Result<Vec<ferrum_meta::Package>, ferrum_meta::MetaError> {
    ferrum_meta::catalog::load_embedded(EMBEDDED)
}

/// Registers this app's document hooks.
pub fn register(hooks: &mut HookRegistry) {
    let site: Arc<dyn ferrum_kernel::Site> = Arc::new(site::IntranetSite);
    keys::remember(&site, hooks.vault());
    hooks
        .register("IntranetSpace", Arc::new(spaces::SpaceHook))
        .register("SpacePost", Arc::new(spaces::PostHook))
        .register("Announcement", Arc::new(announcements::AnnouncementHook))
        .add_site("intranet", site);
    // The connector with Campaigns: only where the newsletter is installed.
    hooks.scoped(&[newsletter::PACKAGE.to_string()], |h| {
        h.register("Newsletter", Arc::new(newsletter::NewsletterHook));
    });
}

/// The manifest of the connector app with Campaigns (`connectors/campaigns/app.yaml`): its package is
/// `intranet_campaigns`, its code this crate's. It ships with Intranet.
pub const CAMPAIGNS_CONNECTOR_MANIFEST: &str = include_str!("../connectors/campaigns/app.yaml");

/// The manifest of the connector app with People (`connectors/people/app.yaml`): its package is `intranet_people`, its
/// code this crate's. It ships with Intranet.
pub const PEOPLE_CONNECTOR_MANIFEST: &str = include_str!("../connectors/people/app.yaml");

/// This app's reports: none of its own yet.
pub fn reports() -> Vec<Arc<dyn ReportSource>> {
    vec![]
}

/// One workspace's upkeep, which the platform runs about once a minute where Intranet is installed, on whichever replica
/// is free, and may run again: announcements past the day they expire are archived, scheduled ones whose time has come
/// are published, and the recipients of targeted ones are brought up to date.
pub async fn maintenance(k: &Kernel, tenant: Uuid) -> Result<()> {
    maintenance_at(k, tenant, chrono::Utc::now()).await
}

/// [`maintenance`] as of `at`: a scheduled announcement is published when its time is not after `at`.
pub async fn maintenance_at(k: &Kernel, tenant: Uuid, at: chrono::DateTime<chrono::Utc>) -> Result<()> {
    let schema = k.registry.schema(tenant).await?;
    let ctx = Ctx::system(tenant, schema);
    let mut tx = k.db.tenant_tx(tenant).await?;
    announcements::archive_expired(k, &ctx, &mut tx).await?;
    tx.commit().await?;
    let published = announcements::publish_due(k, &ctx, at).await;
    let refreshed = announcements::refresh_live(k, &ctx).await;
    published.map(|_| ()).and(refreshed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interface_is_a_release_the_platform_takes() {
        let m = ferrum_apps::AppManifest::parse(MANIFEST).expect("app.yaml");
        assert_eq!(m.routes(), vec![("intranet".to_string(), vec![])]);
        // Announcements are a kind of notification of their own, in the bar and the daily digest unless chosen otherwise.
        let kinds = &m.contributes["shell.notification"];
        assert_eq!((kinds[0]["id"].clone(), kinds[0]["default"].clone()), (serde_json::json!("announcement"), serde_json::json!(["inapp", "digest"])));
        let files = UI.iter().map(|(p, b)| (p.to_string(), b.to_vec())).collect();
        let ui = ferrum_apps::ui::prepare("intranet", files).expect("ui/dist is an interface release");
        assert!(UI.iter().any(|(p, _)| *p == "index.html") && !UI.iter().any(|(p, _)| p.starts_with('.')), "{}", ui.digest);
    }

    #[test]
    fn links_go_to_the_web_or_this_workspace() {
        use spaces::link_ok;
        assert!(link_ok("https://example.com/handbook") && link_ok("http://intranet.local/x") && link_ok("/docs/d/42"));
        for bad in ["javascript:alert(1)", "//evil.example", "data:text/html,hi", "ftp://x", " https://x", "https://x y", "/docs/\n", ""] {
            assert!(!link_ok(bad), "{bad:?}");
        }
    }
}
