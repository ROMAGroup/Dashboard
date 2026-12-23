//! iCalendar (RFC 5545) output for the private per-person feed.

use crate::routes::entries::Entry;

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
        .replace('\r', "")
}

/// Lines longer than 75 octets are folded with CRLF + space.
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for ch in line.chars() {
        let n = ch.len_utf8();
        if count + n > 75 {
            out.push_str("\r\n ");
            count = 1;
        }
        out.push(ch);
        count += n;
    }
    out
}

fn ics_datetime(s: &str) -> String {
    // 2026-03-14T14:30:00Z -> 20260314T143000Z
    s.replace(['-', ':'], "")
}

fn ics_date(s: &str) -> String {
    s.replace('-', "")
}

fn next_day(d: &str) -> String {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
        .map(|d| (d + chrono::Duration::days(1)).format("%Y%m%d").to_string())
        .unwrap_or_else(|_| ics_date(d))
}

/// `more`: some dates are left out. Then the calendar itself says so, today,
/// since nothing else reaches whoever looks at it in their calendar app.
pub fn calendar(name: &str, host: &str, entries: &[Entry], more: bool, stamp: &str) -> String {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".into(),
        "PRODID:-//ROMA//Dashboard//EN".into(),
        "CALSCALE:GREGORIAN".into(),
        format!("X-WR-CALNAME:{}", escape(name)),
    ];
    if more {
        let today = ics_date(&stamp.chars().take(10).collect::<String>());
        lines.extend([
            "BEGIN:VEVENT".into(),
            format!("UID:left-out@{host}"),
            format!("DTSTAMP:{}", ics_datetime(stamp)),
            format!("SUMMARY:{}", escape("Later dates are missing here: there are too many for this calendar. See Dashboard.")),
            format!("DTSTART;VALUE=DATE:{today}"),
            "END:VEVENT".into(),
        ]);
    }
    for e in entries {
        let Some(start) = e.date_start.as_deref().or(e.date_end.as_deref()) else {
            continue;
        };
        lines.push("BEGIN:VEVENT".into());
        lines.push(format!("UID:entry-{}@{}", e.id, host));
        lines.push(format!("DTSTAMP:{}", ics_datetime(stamp)));
        let prefix = match e.kind.as_str() {
            "goal" => "Goal due: ",
            "milestone" => "Milestone: ",
            _ => "",
        };
        lines.push(format!(
            "SUMMARY:{}",
            escape(&format!("{prefix}{}", e.title))
        ));
        if e.all_day || e.kind == "goal" {
            let s: String = start.chars().take(10).collect();
            let end = e
                .date_end
                .as_deref()
                .filter(|_| e.kind != "goal")
                .map(|d| d.chars().take(10).collect::<String>());
            lines.push(format!("DTSTART;VALUE=DATE:{}", ics_date(&s)));
            lines.push(format!(
                "DTEND;VALUE=DATE:{}",
                next_day(end.as_deref().unwrap_or(&s))
            ));
        } else {
            lines.push(format!("DTSTART:{}", ics_datetime(start)));
            if let Some(end) = &e.date_end {
                lines.push(format!("DTEND:{}", ics_datetime(end)));
            }
        }
        if let Some(loc) = e
            .data
            .get("location")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("LOCATION:{}", escape(loc)));
        }
        if !e.body.is_empty() {
            let body: String = e.body.chars().take(2000).collect();
            lines.push(format!("DESCRIPTION:{}", escape(&body)));
        }
        if e.status == "cancelled" {
            lines.push("STATUS:CANCELLED".into());
        }
        lines.push("END:VEVENT".into());
    }
    lines.push("END:VCALENDAR".into());
    lines
        .iter()
        .map(|l| fold(l))
        .collect::<Vec<_>>()
        .join("\r\n")
        + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_and_folding() {
        assert_eq!(escape("a,b;c\nd"), "a\\,b\\;c\\nd");
        let long = "X".repeat(200);
        let folded = fold(&long);
        assert!(folded.split("\r\n").all(|l| l.len() <= 75));
        assert_eq!(folded.replace("\r\n ", ""), long);
    }

    #[test]
    fn date_formats() {
        assert_eq!(ics_datetime("2026-03-14T14:30:00Z"), "20260314T143000Z");
        assert_eq!(next_day("2026-12-31"), "20270101");
    }
}
