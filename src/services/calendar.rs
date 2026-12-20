use std::{
    collections::BTreeSet,
    fs::OpenOptions,
    io::{BufReader, Cursor, Read},
    os::{unix::fs::OpenOptionsExt, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Days, Local, Months, NaiveDate, NaiveDateTime, TimeZone, Utc};
use ical::{IcalParser, property::Property};
use notify::{RecursiveMode, Watcher};
use rrule::{RRule, RRuleSet, Tz, Unvalidated};

use super::{Input, Sink, ping};
use crate::model::{AgendaItem, Command, Event, Provider, Status, clean_label};

const MAX_FILE: u64 = 512 * 1024;
const MAX_OCCURRENCES: u16 = 64;

pub fn run(
    mut input: Input,
    sink: Sink,
    notify_wire: UnixStream,
    mut month: NaiveDate,
    paths: Vec<PathBuf>,
) {
    let changed = Arc::new(AtomicBool::new(false));
    let flag = changed.clone();
    let tz_changed = Arc::new(AtomicBool::new(false));
    let tz_flag = tz_changed.clone();
    let watched_files = paths.clone();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        if let Ok(event) = result
            && !event.kind.is_access()
        {
            if event
                .paths
                .iter()
                .any(|path| path == Path::new("/etc/localtime"))
            {
                tz_flag.store(true, Ordering::Release);
                ping(&notify_wire);
            }
            if event.paths.iter().any(|path| watched_files.contains(path)) {
                flag.store(true, Ordering::Release);
                ping(&notify_wire);
            }
        }
    })
    .ok();
    if let Some(watcher) = &mut watcher {
        let directories: BTreeSet<_> = paths.iter().filter_map(|path| path.parent()).collect();
        for path in directories {
            let _ = watcher.watch(path, RecursiveMode::NonRecursive);
        }
        let _ = watcher.watch(Path::new("/etc"), RecursiveMode::NonRecursive);
    }
    let mut refresh = Some(Instant::now());
    loop {
        if !input.drain() {
            return;
        }
        while let Ok(request) = input.commands.try_recv() {
            if let Command::Agenda(value) = request.command {
                month = value;
                refresh = Some(Instant::now());
            }
        }
        if tz_changed.swap(false, Ordering::AcqRel) {
            sink.send(Event::Resume);
            refresh = Some(Instant::now());
        }
        if changed.swap(false, Ordering::AcqRel) {
            refresh.get_or_insert_with(|| Instant::now() + Duration::from_millis(100));
        }
        if refresh.is_some_and(|at| at <= Instant::now()) {
            sink.snapshot(
                Provider::Calendar,
                Event::Calendar(month, read_month(&paths, month)),
            );
            refresh = None;
        }
        if input
            .wait(
                None,
                refresh.map(|at| at.saturating_duration_since(Instant::now())),
            )
            .is_err()
        {
            return;
        }
    }
}

fn read_month(paths: &[PathBuf], month: NaiveDate) -> Status<Vec<AgendaItem>> {
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut data = Vec::new();
    let mut issues = 0;
    for path in paths {
        let result = read_file(path).and_then(|bytes| {
            let (events, skipped) = parse_month(&bytes, month, deadline)?;
            data.extend(events);
            issues += skipped;
            Ok(())
        });
        if result.is_err() {
            issues += 1;
        }
        if Instant::now() >= deadline {
            issues += 1;
            break;
        }
    }
    data.sort_by(|a, b| (&a.date, &a.time, &a.title).cmp(&(&b.date, &b.time, &b.title)));
    data.dedup_by(|a, b| a.date == b.date && a.time == b.time && a.title == b.title);
    data.truncate(128);
    if issues == 0 {
        Status::Available(data)
    } else {
        Status::Error {
            message: format!("{issues} calendar entries or files could not be loaded"),
            previous: Some(data),
        }
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_FILE,
        "calendar must be a regular file up to 512 KiB"
    );
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "calendar was enlarged while being read"
    );
    Ok(bytes)
}

fn parse_month(
    bytes: &[u8],
    month: NaiveDate,
    deadline: Instant,
) -> Result<(Vec<AgendaItem>, usize)> {
    let end = month
        .checked_add_months(Months::new(1))
        .context("end of calendar range")?;
    let mut items = Vec::new();
    let mut scanned = 0;
    let mut skipped = 0;
    for calendar in IcalParser::new(BufReader::new(Cursor::new(bytes))) {
        let calendar = calendar?;
        for event in calendar.events {
            if scanned == 512 || Instant::now() >= deadline {
                return Ok((items, skipped + 1));
            }
            scanned += 1;
            if expand(&event.properties, month, end, &mut items).is_err() {
                skipped += 1;
            }
        }
    }
    Ok((items, skipped))
}

fn expand(
    properties: &[Property],
    month: NaiveDate,
    end: NaiveDate,
    out: &mut Vec<AgendaItem>,
) -> Result<()> {
    let prop = |name: &str| properties.iter().find(|p| p.name == name);
    if prop("STATUS").and_then(|p| p.value.as_deref()) == Some("CANCELLED") {
        return Ok(());
    }
    ensure!(
        prop("RECURRENCE-ID").is_none() && prop("EXRULE").is_none(),
        "unsupported recurrence override"
    );
    let start = prop("DTSTART").context("event has no start")?;
    let (start, all_day) = parse_date(start, start.value.as_deref().context("missing DTSTART")?)?;
    let span = if all_day {
        prop("DTEND")
            .and_then(|p| p.value.as_deref().and_then(|v| parse_date(p, v).ok()))
            .map_or(1, |(finish, _)| {
                (finish.date_naive() - start.date_naive())
                    .num_days()
                    .clamp(1, 366) as u64
            })
    } else {
        1
    };
    let title = prop("SUMMARY")
        .and_then(|p| p.value.as_deref())
        .map(unescape)
        .unwrap_or_else(|| "Event".into());

    let zone = if all_day { Tz::UTC } else { Tz::LOCAL };
    let first = month.checked_sub_days(Days::new(span)).unwrap_or(month);
    let midnight = |date: NaiveDate| {
        zone.from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
            .earliest()
            .unwrap_or_else(|| zone.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap()))
    };
    let mut series = RRuleSet::new(start)
        .rdate(start)
        .after(midnight(first))
        .before(midnight(end));
    for rule in properties.iter().filter(|p| p.name == "RRULE").take(2) {
        let rule = rule.value.as_deref().context("empty recurrence rule")?;
        ensure!(
            rule.len() <= 512
                && !["FREQ=SECONDLY", "FREQ=MINUTELY", "FREQ=HOURLY"]
                    .iter()
                    .any(|p| rule.contains(p)),
            "subdaily recurrence is unsupported"
        );
        let rule: RRule<Unvalidated> = rule.parse()?;
        series = series.rrule(rule.validate(start)?);
    }
    for property in properties
        .iter()
        .filter(|p| matches!(p.name.as_str(), "EXDATE" | "RDATE"))
        .take(32)
    {
        if let Some(values) = property.value.as_deref() {
            for value in values.split(',').take(64) {
                let (date, _) = parse_date(property, value)?;
                series = if property.name == "EXDATE" {
                    series.exdate(date)
                } else {
                    series.rdate(date)
                };
            }
        }
    }
    for occurrence in series
        .all(MAX_OCCURRENCES)
        .dates
        .into_iter()
        .collect::<BTreeSet<_>>()
    {
        if all_day {
            for offset in 0..span {
                let Some(date) = occurrence.date_naive().checked_add_days(Days::new(offset)) else {
                    break;
                };
                if date >= month && date < end {
                    out.push(AgendaItem {
                        date,
                        time: None,
                        title: title.clone(),
                    });
                }
            }
        } else {
            let local = occurrence.with_timezone(&Local);
            let date = local.date_naive();
            if date >= month && date < end {
                out.push(AgendaItem {
                    date,
                    time: Some(local.format("%H:%M").to_string()),
                    title: title.clone(),
                });
            }
        }
        if out.len() >= 512 {
            break;
        }
    }
    Ok(())
}

fn parse_date(property: &Property, value: &str) -> Result<(DateTime<Tz>, bool)> {
    if value.len() == 8 {
        let date = NaiveDate::parse_from_str(value, "%Y%m%d")?;
        return Ok((
            Tz::UTC.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap()),
            true,
        ));
    }
    let format = if value.ends_with('Z') {
        "%Y%m%dT%H%M%SZ"
    } else {
        "%Y%m%dT%H%M%S"
    };
    let time = NaiveDateTime::parse_from_str(value, format)?;
    if value.ends_with('Z') {
        return Ok((Utc.from_utc_datetime(&time).with_timezone(&Tz::UTC), false));
    }
    let tzid = property
        .params
        .as_ref()
        .into_iter()
        .flatten()
        .find(|(k, _)| k == "TZID")
        .and_then(|(_, values)| values.first());
    let zone = match tzid {
        Some(name) => Tz::from(
            name.parse::<chrono_tz::Tz>()
                .map_err(|_| anyhow::anyhow!("unknown IANA TZID"))?,
        ),
        None => Tz::LOCAL,
    };
    Ok((
        zone.from_local_datetime(&time)
            .earliest()
            .context("nonexistent local event time")?,
        false,
    ))
}

fn unescape(source: &str) -> String {
    let mut chars = source.chars();
    let mut text = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            text.push(c);
            continue;
        }
        if let Some(next) = chars.next() {
            text.push(if matches!(next, 'n' | 'N') { ' ' } else { next });
        }
    }
    clean_label(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;
    #[test]
    fn a14_recurrence_dates_and_exclusions() {
        let date = NaiveDate::from_ymd_opt(2024, 2, 1).unwrap();
        let data = include_bytes!("../../fixtures/calendar.ics");
        let (items, skipped) =
            parse_month(data, date, Instant::now() + Duration::from_secs(2)).unwrap();
        assert_eq!(skipped, 1);
        let days: Vec<_> = items
            .iter()
            .filter(|item| item.title == "Workshop")
            .map(|item| item.date)
            .collect();
        assert_eq!(days, [date, date.with_day(15).unwrap()]);
        assert!(
            items
                .iter()
                .any(|item| item.date == date.with_day(29).unwrap() && item.title == "Leap day")
        );
        assert!(
            items
                .iter()
                .any(|item| item.date == date && item.title == "Across the boundary")
        );
        assert_eq!(
            items
                .iter()
                .filter(|item| item.title == "IANA meeting")
                .count(),
            1
        );
    }
}
