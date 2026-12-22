//! Package reports from agents (ADR-0031): the latest one per server in
//! `server_packages`, with `servers.reboot_required` and
//! `servers.packages_reported_at`. Windows agents report their updates
//! with a title, classification, severity and size (ADR-0049), and where
//! they come from in `servers.windows_update_source` (ADR-0086). Linux
//! agents report their system volumes too, in `server_storage` (ADR-0094).
//! Third-party apps go to their own tables (ADR-0138), and the major
//! upgrade part to `server_major_upgrades` (ADR-0182).

use monitorflow_common::proto::v1::{Package, PackageReport};
use sqlx::PgPool;

use super::third_party::{self, fits};
use super::update_source::UpdateSource;
use crate::remediation::snapshot::local;

/// Packages kept from one report; a Debian or RHEL host has a few
/// thousand.
pub const MAX_PACKAGES: usize = 50_000;

#[derive(Debug, Clone)]
pub struct PackageStore {
    pool: PgPool,
}

/// Fits the columns of `server_packages`.
fn storable(package: &Package) -> bool {
    !package.name.is_empty()
        && fits(&package.name, 256)
        && fits(&package.arch, 64)
        && fits(&package.version, 256)
        && fits(&package.upgradable_version, 256)
        && fits(&package.title, 1024)
        && fits(&package.classification, 128)
        && fits(&package.severity, 32)
        && i64::try_from(package.size_bytes).is_ok()
}

/// Most held names kept from one report.
pub const MAX_HELD: usize = 10_000;

/// The names `report` says the host holds, those that fit a package name.
fn held(report: &PackageReport) -> Vec<&str> {
    report
        .held
        .iter()
        .filter(|name| !name.is_empty() && fits(name, 256))
        .take(MAX_HELD)
        .map(String::as_str)
        .collect()
}

impl PackageStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Replaces the inventory of the agent `peer_id` with `report`. False
    /// when nothing changed: no such server, or a report collected no
    /// later than the stored one, as when two arrive out of order. Entries
    /// that do not fit the schema are dropped.
    pub async fn replace(
        &self,
        peer_id: &str,
        report: &PackageReport,
    ) -> Result<bool, sqlx::Error> {
        let collected_at =
            (report.collected_at_unix_ms > 0).then(|| report.collected_at_unix_ms as f64 / 1000.0);
        let mut tx = self.pool.begin().await?;
        let server: Option<(uuid::Uuid, bool)> = sqlx::query_as(
            "SELECT id, packages_reported_at IS NOT NULL FROM servers
             WHERE peer_id = $1
               AND (packages_reported_at IS NULL
                    OR packages_reported_at < COALESCE(to_timestamp($2), now()))
             FOR UPDATE",
        )
        .bind(peer_id)
        .bind(collected_at)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((server, had_report)) = server else {
            return Ok(false);
        };
        let packages: Vec<&Package> = report
            .packages
            .iter()
            .filter(|p| storable(p))
            .take(MAX_PACKAGES)
            .collect();
        let column = |f: fn(&Package) -> &String| -> Vec<&str> {
            packages.iter().map(|p| f(p).as_str()).collect()
        };
        let old: Vec<(String, String, String)> = sqlx::query_as(
            "DELETE FROM server_packages WHERE server_id = $1 RETURNING name, arch, version",
        )
        .bind(server)
        .fetch_all(&mut *tx)
        .await?;
        // What changed goes in the inventory's history (ADR-0187), from
        // the second report on.
        if had_report {
            let new: Vec<(&str, &str, &str)> = packages
                .iter()
                .map(|p| (p.name.as_str(), p.arch.as_str(), p.version.as_str()))
                .collect();
            crate::server_inventory::package_changes(&old, &new)
                .write(&mut tx, server)
                .await?;
        }
        let sizes: Vec<i64> = packages.iter().map(|p| p.size_bytes as i64).collect();
        let reboots: Vec<bool> = packages.iter().map(|p| p.reboot_required).collect();
        sqlx::query(
            "INSERT INTO server_packages (server_id, name, arch, version, upgradable_version,
                 title, classification, severity, size_bytes, reboot_required)
             SELECT $1, name, arch, version, NULLIF(upgradable, ''), NULLIF(title, ''),
                 NULLIF(classification, ''), NULLIF(severity, ''), NULLIF(size, 0), reboot
             FROM UNNEST($2::text[], $3::text[], $4::text[], $5::text[], $6::text[],
                         $7::text[], $8::text[], $9::bigint[], $10::boolean[])
                 AS p (name, arch, version, upgradable, title, classification, severity,
                       size, reboot)
             ON CONFLICT DO NOTHING",
        )
        .bind(server)
        .bind(column(|p| &p.name))
        .bind(column(|p| &p.arch))
        .bind(column(|p| &p.version))
        .bind(column(|p| &p.upgradable_version))
        .bind(column(|p| &p.title))
        .bind(column(|p| &p.classification))
        .bind(column(|p| &p.severity))
        .bind(sizes)
        .bind(reboots)
        .execute(&mut *tx)
        .await?;
        // What the host holds itself (ADR-0237); names it reports but has
        // not installed mark nothing.
        sqlx::query(
            "UPDATE server_packages SET held = true WHERE server_id = $1 AND name = ANY($2)",
        )
        .bind(server)
        .bind(held(report))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE servers SET reboot_required = $2,
                 packages_reported_at = COALESCE(to_timestamp($3), now()),
                 windows_update_source = $4
             WHERE id = $1",
        )
        .bind(server)
        .bind(report.reboot_required)
        .bind(collected_at)
        .bind(
            report
                .windows_update_source
                .as_ref()
                .and_then(UpdateSource::from_report)
                .map(sqlx::types::Json),
        )
        .execute(&mut *tx)
        .await?;
        third_party::store(&mut tx, server, report).await?;
        local::store(&mut *tx, server, report.storage.as_deref()).await?;
        super::major_upgrade::store(&mut *tx, server, report.major_upgrade.as_deref()).await?;
        tx.commit().await?;
        Ok(true)
    }
}
