//! The `events:*` console commands, with the PHP twin's names and options.

use laravel::console::{Console, command};

use crate::data::{RepairOptions, SweepOptions};
use crate::enums::FindingSeverity;
use crate::models::Venue;

/// Expire held seats, promote waitlists and send due reminders.
#[command("events:sweep")]
pub async fn sweep(
    /// At most this many events per pass.
    #[arg(long)]
    limit: Option<usize>,
    /// Events per batch.
    #[arg(long, default_value_t = 100)]
    chunk: usize,
    console: &mut Console,
) -> laravel::Result<u8> {
    let result = crate::events()
        .sweep(SweepOptions {
            limit,
            chunk: chunk.max(1),
        })
        .await?;
    console.table(
        ["", ""],
        [
            ["Events with lapsed holds".to_owned(), result.events.to_string()],
            ["Holds expired".to_owned(), result.expired_holds.to_string()],
            ["Promoted from the waitlist".to_owned(), result.promoted.to_string()],
            [
                "Reminders sent".to_owned(),
                format!("{} ({} recipients)", result.reminders, result.notified),
            ],
        ],
    );
    Ok(0)
}

/// Repair counters and orphaned RSVPs.
#[command("events:repair")]
pub async fn repair(
    /// Recompute the counters.
    #[arg(long)]
    counts: bool,
    /// Release RSVPs of deleted attendees.
    #[arg(long)]
    orphans: bool,
    /// Report without writing.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let both = !counts && !orphans;
    let report = crate::events()
        .repair(RepairOptions {
            counts: both || counts,
            orphans: both || orphans,
            dry_run,
            ..RepairOptions::default()
        })
        .await?;
    let suffix = if report.dry_run {
        " (dry run: nothing written)"
    } else {
        ""
    };
    console.table(
        ["", ""],
        [
            ["Events checked".to_owned(), report.events_checked.to_string()],
            [format!("Counters fixed{suffix}"), report.counters_fixed.to_string()],
            [
                format!("Orphaned RSVPs released{suffix}"),
                report.orphans_released.to_string(),
            ],
        ],
    );
    Ok(0)
}

/// Geocode venues from their addresses.
#[command("events:geocode")]
pub async fn geocode(
    /// Only venues without coordinates (the default).
    #[arg(long)]
    missing: bool,
    /// One venue id.
    #[arg(long)]
    venue: Option<i64>,
    /// Geocode venues that already have coordinates.
    #[arg(long)]
    force: bool,
    /// Venues per batch.
    #[arg(long, default_value_t = 100)]
    chunk: usize,
    console: &mut Console,
) -> laravel::Result<u8> {
    // Live venues only (a trashed one is never geocoded), by id in chunks: `--missing` keeps
    // even `--force` and `--venue` to venues without coordinates.
    let scope = || {
        let mut query = Venue::query().filter(Venue::live());
        if let Some(id) = venue {
            query = query.filter(Venue::id.eq(id));
        }
        if missing || (venue.is_none() && !force) {
            query = query.filter(Venue::latitude.is_null() | Venue::longitude.is_null());
        }
        query
    };
    let size = u64::try_from(chunk.max(1)).unwrap_or(u64::MAX);
    let (mut done, mut failed, mut after) = (0_u64, 0_u64, 0_i64);
    loop {
        let batch = scope()
            .filter(Venue::id.gt(after))
            .order_by(Venue::id.asc())
            .limit(size)
            .get()
            .await?;
        let Some(last) = batch.last().map(|venue| venue.id) else {
            break;
        };
        after = last;
        for venue in batch {
            match crate::events().venues().geocode(&venue, force).await {
                Ok(located) if located.coordinates().is_some() => done += 1,
                Ok(_) => failed += 1,
                Err(problem) => {
                    failed += 1;
                    console.warn(format!("Venue {}: {problem}", venue.id));
                }
            }
        }
    }
    console.table(
        ["", ""],
        [
            ["Geocoded".to_owned(), done.to_string()],
            ["Not found".to_owned(), failed.to_string()],
        ],
    );
    Ok(0)
}

/// Check the events installation.
#[command("events:doctor")]
pub async fn doctor(
    /// Also compare every event's counters with a recount.
    #[arg(long)]
    counts: bool,
    /// Print the findings as JSON.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let findings = crate::doctor::run(counts).await;
    let failed = findings
        .iter()
        .any(|finding| finding.severity == FindingSeverity::Error);
    let code = u8::from(failed);
    if json {
        console.line(serde_json::to_string_pretty(&findings).unwrap_or_else(|_| "[]".to_owned()));
        return Ok(code);
    }
    if findings.is_empty() {
        console.info("Everything looks right.");
        return Ok(0);
    }
    for finding in &findings {
        let line = format!("[{}] {}", finding.check, finding.message);
        if finding.severity == FindingSeverity::Error {
            console.error(line);
        } else {
            console.warn(line);
        }
    }
    Ok(code)
}

/// Install events: print the key types and the next steps (migrations run from the provider).
#[command("events:install")]
pub async fn install(console: &mut Console) -> laravel::Result<u8> {
    let config = crate::config::EventsConfig::current();
    console.info("Key types — these must agree before you migrate:");
    console.table(
        ["", ""],
        [
            ["events.primary_key_type".to_owned(), config.primary_key_type.clone()],
            ["events.key_type".to_owned(), config.key_type.clone()],
        ],
    );
    console.new_line();
    console.info("Next steps");
    console.line("  1. laravel migrate");
    console.line("  2. Implement Attendee (and Organizer) for your user model and register them on the provider.");
    console.line("  3. Schedule the sweeps:");
    console.line("     schedule.command(\"events:sweep\").every_minute();");
    console.line("     schedule.command(\"lifecycle:sweep\").every_minute();");
    console.line("  4. Paid ticket types: bind your CollectsAdmissionPayment collector.");
    console.line("  5. laravel events:doctor");
    Ok(0)
}
