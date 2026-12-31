//! Readers for the files CI tools already write: JUnit XML, lcov, Cobertura,
//! coverage summaries, benchmark JSON, SARIF and compiler output. Each turns a
//! file into the small summary the Dashboard needs, never the raw content.

use std::collections::BTreeMap;
use std::error::Error;

use health_report::{
    Benchmark, Coverage, Diagnostics, Failure, SecurityScan, Suite, clean, limits,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde_json::Value;

fn attr(e: &BytesStart, name: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref().as_bytes() == name)
        .and_then(|a| {
            a.normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned())
        })
}

/// What is wrong with the XML. The error itself names only the kind; the detail
/// is its source. For a wrong end tag that quotes the file, all from `</` to the
/// next `>`, and this ends up in CI logs: so it is redacted, short and one line.
fn reason(e: &quick_xml::Error) -> String {
    match e.source() {
        Some(detail) => {
            let detail = clean(&detail.to_string(), limits::NAME_CHARS);
            format!("{e}: {}", detail.replace(['\n', '\t'], " "))
        }
        None => e.to_string(),
    }
}

type RawSuite = (String, Option<u64>, Vec<Case>);

fn suite_head(e: &BytesStart) -> RawSuite {
    let name = attr(e, b"name").unwrap_or_else(|| "tests".into());
    let time = attr(e, b"time")
        .and_then(|t| t.parse::<f64>().ok())
        .map(|t| (t * 1000.0) as u64);
    (name, time, vec![])
}

fn case_head(e: &BytesStart) -> Case {
    Case {
        name: attr(e, b"name").unwrap_or_default(),
        class: attr(e, b"classname").unwrap_or_default(),
        file: attr(e, b"file"),
        line: attr(e, b"line").and_then(|l| l.parse().ok()),
        time_ms: attr(e, b"time")
            .and_then(|t| t.parse::<f64>().ok())
            .map(|t| (t * 1000.0) as u64)
            .unwrap_or(0),
        ..Case::default()
    }
}

/// The open suite, or a "tests" suite for cases outside any (some tools do that).
fn current(suites: &mut Vec<RawSuite>, stack: &[usize]) -> usize {
    match stack.last() {
        Some(&i) => i,
        None => {
            if suites.last().is_none_or(|s| s.0 != "tests") {
                suites.push(("tests".into(), None, vec![]));
            }
            suites.len() - 1
        }
    }
}

#[derive(Default)]
struct Case {
    name: String,
    class: String,
    file: Option<String>,
    line: Option<u32>,
    time_ms: u64,
    failed: bool,
    skipped: bool,
    flaky: bool,
    message: String,
}

/// Parses one JUnit XML document into suites. Counts come from the test cases
/// themselves, not from summary attributes, which tools fill in unevenly.
pub fn junit(xml: &str, group: Option<&str>) -> Result<Vec<Suite>, String> {
    let mut reader = Reader::from_str(xml);
    let mut suites: Vec<RawSuite> = vec![];
    let mut stack: Vec<usize> = vec![];
    let mut case: Option<Case> = None;
    let mut in_msg = false;
    loop {
        let ev = reader.read_event().map_err(|e| {
            format!(
                "invalid XML at byte {}: {}",
                reader.buffer_position(),
                reason(&e)
            )
        })?;
        match ev {
            Event::Start(e) if e.name().as_ref().as_bytes() == b"testsuite" => {
                suites.push(suite_head(&e));
                stack.push(suites.len() - 1);
            }
            // `<testsuite/>` has no end tag and no cases.
            Event::Empty(e) if e.name().as_ref().as_bytes() == b"testsuite" => {
                suites.push(suite_head(&e))
            }
            Event::End(e) if e.name().as_ref().as_bytes() == b"testsuite" => {
                stack.pop();
            }
            Event::Start(e) if e.name().as_ref().as_bytes() == b"testcase" => {
                case = Some(case_head(&e))
            }
            Event::Empty(e) if e.name().as_ref().as_bytes() == b"testcase" => {
                let i = current(&mut suites, &stack);
                suites[i].2.push(case_head(&e));
            }
            Event::End(e) if e.name().as_ref().as_bytes() == b"testcase" => {
                in_msg = false;
                if let Some(c) = case.take() {
                    let i = current(&mut suites, &stack);
                    suites[i].2.push(c);
                }
            }
            Event::Start(e) | Event::Empty(e) => {
                let tag = e.name().as_ref().as_bytes().to_vec();
                if let Some(c) = case.as_mut() {
                    match tag.as_slice() {
                        b"failure" | b"error" => {
                            c.failed = true;
                            if let Some(m) = attr(&e, b"message") {
                                c.message = m;
                            }
                            in_msg = true;
                        }
                        b"skipped" => c.skipped = true,
                        b"flakyFailure" | b"flakyError" | b"rerunFailure" | b"rerunError" => {
                            c.flaky = true
                        }
                        _ => {}
                    }
                }
            }
            Event::End(e) => {
                if matches!(e.name().as_ref().as_bytes(), b"failure" | b"error") {
                    in_msg = false;
                }
            }
            Event::Text(t) if in_msg => {
                if let Some(c) = case.as_mut() {
                    let text = t.xml10_content();
                    let excerpt: String = text.lines().take(30).collect::<Vec<_>>().join("\n");
                    if !excerpt.trim().is_empty() {
                        if !c.message.is_empty() {
                            c.message.push('\n');
                        }
                        c.message.push_str(&excerpt);
                    }
                }
            }
            Event::CData(t) if in_msg => {
                if let Some(c) = case.as_mut() {
                    let text = t.xml10_content();
                    let excerpt: String = text.lines().take(30).collect::<Vec<_>>().join("\n");
                    if !c.message.is_empty() {
                        c.message.push('\n');
                    }
                    c.message.push_str(&excerpt);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    // Merge suites that share a name (e.g. one file per class).
    let mut merged: BTreeMap<String, Suite> = BTreeMap::new();
    for (name, time, cases) in suites {
        if cases.is_empty() {
            continue;
        }
        let s = merged.entry(name.clone()).or_insert_with(|| Suite {
            name: clean(&name, limits::NAME_CHARS),
            group: group.map(str::to_string),
            tests: 0,
            passed: 0,
            failed: 0,
            skipped: 0,
            duration_ms: Some(0),
            failures: vec![],
            flaky: vec![],
        });
        let case_time: u64 = cases.iter().map(|c| c.time_ms).sum();
        s.duration_ms = Some(s.duration_ms.unwrap_or(0) + time.unwrap_or(case_time));
        for c in cases {
            s.tests += 1;
            let full = if c.class.is_empty() || c.class == name || c.name.starts_with(&c.class) {
                c.name.clone()
            } else {
                format!("{}::{}", c.class, c.name)
            };
            if c.failed {
                s.failed += 1;
                s.failures.push(Failure {
                    test: clean(&full, limits::NAME_CHARS),
                    message: clean(&c.message, limits::MESSAGE_CHARS),
                    file: c.file.map(|f| clean(&f, 300)),
                    line: c.line,
                });
            } else if c.skipped {
                s.skipped += 1;
            } else {
                s.passed += 1;
                if c.flaky {
                    s.flaky.push(clean(&full, limits::NAME_CHARS));
                }
            }
        }
    }
    Ok(merged.into_values().collect())
}

/// Line (and branch) coverage from lcov, Cobertura XML or a JSON summary
/// (Istanbul `coverage-summary.json`, `cargo llvm-cov --json --summary-only`,
/// or `{"lines": 84.2}`).
pub fn coverage(text: &str) -> Result<Coverage, String> {
    let t = text.trim_start();
    if t.starts_with('{') {
        let v: Value = serde_json::from_str(t).map_err(|e| format!("coverage JSON: {e}"))?;
        let pick = |p: &[&str]| -> Option<f64> {
            let mut cur = &v;
            for k in p {
                cur = if let Ok(i) = k.parse::<usize>() {
                    cur.get(i)?
                } else {
                    cur.get(*k)?
                };
            }
            cur.as_f64()
        };
        let lines = pick(&["total", "lines", "pct"])
            .or_else(|| pick(&["data", "0", "totals", "lines", "percent"]))
            .or_else(|| pick(&["lines"]))
            .ok_or("coverage JSON: no line percentage found")?;
        let branches = pick(&["total", "branches", "pct"])
            .or_else(|| pick(&["data", "0", "totals", "branches", "percent"]))
            .or_else(|| pick(&["branches"]));
        return Ok(Coverage { lines, branches });
    }
    if t.starts_with('<') {
        let mut reader = Reader::from_str(t);
        loop {
            match reader
                .read_event()
                .map_err(|e| format!("coverage XML: {}", reason(&e)))?
            {
                Event::Start(e) | Event::Empty(e)
                    if e.name().as_ref().as_bytes() == b"coverage" =>
                {
                    let rate = |n: &[u8]| {
                        attr(&e, n)
                            .and_then(|v| v.parse::<f64>().ok())
                            .map(|r| r * 100.0)
                    };
                    let lines = rate(b"line-rate").ok_or("Cobertura XML: no line-rate")?;
                    return Ok(Coverage {
                        lines,
                        branches: rate(b"branch-rate"),
                    });
                }
                Event::Eof => return Err("coverage XML: no <coverage> element".into()),
                _ => {}
            }
        }
    }
    // lcov
    let (mut lf, mut lh, mut bf, mut bh) = (0u64, 0u64, 0u64, 0u64);
    for line in t.lines() {
        let num = |p: &str| {
            line.strip_prefix(p)
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        if let Some(v) = num("LF:") {
            lf += v;
        } else if let Some(v) = num("LH:") {
            lh += v;
        } else if let Some(v) = num("BRF:") {
            bf += v;
        } else if let Some(v) = num("BRH:") {
            bh += v;
        }
    }
    if lf == 0 {
        return Err("coverage: not lcov, Cobertura XML or a JSON summary".into());
    }
    let pct = |h: u64, f: u64| (h as f64 / f as f64 * 10000.0).round() / 100.0;
    Ok(Coverage {
        lines: pct(lh, lf),
        branches: (bf > 0).then(|| pct(bh, bf)),
    })
}

/// `[{"name", "value", "unit", "lower_is_better"?}]`, optionally wrapped in
/// `{"benchmarks": [...]}`. The array form matches github-action-benchmark's
/// custom format.
pub fn benchmarks(text: &str) -> Result<Vec<Benchmark>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("benchmarks JSON: {e}"))?;
    let list = v
        .get("benchmarks")
        .unwrap_or(&v)
        .as_array()
        .ok_or("benchmarks JSON must be an array")?;
    list.iter()
        .map(|b| {
            let name = b["name"].as_str().ok_or("every benchmark needs a name")?;
            let value = b["value"]
                .as_f64()
                .ok_or_else(|| format!("benchmark {name:?} needs a numeric value"))?;
            Ok(Benchmark {
                name: clean(name, limits::NAME_CHARS),
                value,
                unit: clean(b["unit"].as_str().unwrap_or(""), 20),
                lower_is_better: b["lower_is_better"].as_bool().unwrap_or(true),
            })
        })
        .collect()
}

/// Counts findings by severity in a SARIF file. Uses each rule's
/// `security-severity` score when present (as GitHub code scanning does),
/// otherwise the result level.
pub fn sarif(text: &str) -> Result<Vec<SecurityScan>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("SARIF: {e}"))?;
    let runs = v["runs"].as_array().ok_or("SARIF: no runs")?;
    let mut out = vec![];
    for run in runs {
        let driver = &run["tool"]["driver"];
        let tool = driver["name"].as_str().unwrap_or("scanner");
        let mut rule_score: BTreeMap<String, f64> = BTreeMap::new();
        for r in driver["rules"].as_array().into_iter().flatten() {
            if let (Some(id), Some(s)) = (r["id"].as_str(), score(&r["properties"])) {
                rule_score.insert(id.to_string(), s);
            }
        }
        let mut scan = SecurityScan {
            tool: clean(tool, limits::NAME_CHARS),
            critical: 0,
            high: 0,
            medium: 0,
            low: 0,
        };
        for res in run["results"].as_array().into_iter().flatten() {
            let s = score(&res["properties"]).or_else(|| {
                res["ruleId"]
                    .as_str()
                    .and_then(|id| rule_score.get(id).copied())
            });
            let bucket = match s {
                Some(s) if s >= 9.0 => 3,
                Some(s) if s >= 7.0 => 2,
                Some(s) if s >= 4.0 => 1,
                Some(_) => 0,
                None => match res["level"].as_str().unwrap_or("warning") {
                    "error" => 2,
                    "warning" => 1,
                    _ => 0,
                },
            };
            match bucket {
                3 => scan.critical += 1,
                2 => scan.high += 1,
                1 => scan.medium += 1,
                _ => scan.low += 1,
            }
        }
        out.push(scan);
    }
    Ok(out)
}

fn score(props: &Value) -> Option<f64> {
    let s = &props["security-severity"];
    s.as_f64()
        .or_else(|| s.as_str().and_then(|v| v.parse().ok()))
}

/// Counts warnings and errors in compiler or linter output and keeps a few
/// short, redacted examples. The output itself is never sent.
pub fn diagnostics(text: &str) -> Diagnostics {
    let mut d = Diagnostics::default();
    for line in text.lines() {
        let l = line.trim_start().to_ascii_lowercase();
        let is = |kind: &str| {
            l.starts_with(&format!("{kind}:"))
                || l.starts_with(&format!("{kind}["))
                || l.starts_with(&format!("::{kind}"))
                || l.contains(&format!(": {kind}:"))
                || l.contains(&format!(" {kind} ts"))
        };
        let kind = if is("error") {
            d.errors += 1;
            "error"
        } else if is("warning") {
            d.warnings += 1;
            "warning"
        } else {
            continue;
        };
        if d.samples.len() < 10 && (kind == "error" || d.samples.len() < 5) {
            d.samples.push(clean(line, 300));
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    const JUNIT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites>
  <testsuite name="physics" tests="4" time="0.5">
    <testcase classname="physics" name="step_is_stable" time="0.1"/>
    <testcase classname="physics" name="gravity" time="0.2">
      <failure message="expected 9.8, got 9.6">at src/physics.rs:42
password=hunter2</failure>
    </testcase>
    <testcase classname="physics" name="later" time="0"><skipped/></testcase>
    <testcase classname="physics" name="wobbly" time="0.1"><flakyFailure message="timeout"/></testcase>
  </testsuite>
  <testsuite name="render" tests="1">
    <testcase name="clear" time="0.01"><error><![CDATA[panic: boom]]></error></testcase>
  </testsuite>
  <testsuite name="empty"/>
</testsuites>"#;

    #[test]
    fn junit_counts_cases_and_redacts_messages() {
        let s = junit(JUNIT, Some("unit")).unwrap();
        assert_eq!(s.len(), 2);
        let p = &s[0];
        assert_eq!(
            (p.name.as_str(), p.tests, p.passed, p.failed, p.skipped),
            ("physics", 4, 2, 1, 1)
        );
        assert_eq!(p.group.as_deref(), Some("unit"));
        assert_eq!(p.flaky, vec!["wobbly".to_string()]);
        assert_eq!(p.duration_ms, Some(500));
        assert!(
            p.failures[0]
                .message
                .starts_with("expected 9.8, got 9.6\nat src/physics.rs:42")
        );
        assert!(!p.failures[0].message.contains("hunter2"));
        let r = &s[1];
        assert_eq!((r.failed, r.failures[0].test.as_str()), (1, "clear"));
        assert_eq!(r.failures[0].message, "panic: boom");
    }

    #[test]
    fn junit_single_suite_root() {
        let s = junit(
            r#"<testsuite name="a"><testcase name="x"/><testcase name="y"/></testsuite>"#,
            None,
        )
        .unwrap();
        assert_eq!((s[0].tests, s[0].passed), (2, 2));
        assert!(
            junit("<testsuite><testcase", None).is_err()
                || junit("<testsuite><testcase", None).unwrap().len() <= 1
        );
    }

    #[test]
    fn broken_xml_says_what_is_wrong_and_no_more() {
        let secret = r#"<testsuite><testcase name="a"><failure message="hunter2">hunter2"#;
        assert_eq!(
            junit(&format!("{secret}</fail>"), None).unwrap_err(),
            "invalid XML at byte 71: ill-formed XML: expected `</failure>`, but `</fail>` was found"
        );
        assert_eq!(
            junit(&format!("{secret}<b c=\"hunter2>"), None).unwrap_err(),
            "invalid XML at byte 78: syntax error: attribute value not closed: `\"` not found before end of input"
        );
        assert_eq!(
            coverage("<report>hunter2</coverage>").unwrap_err(),
            "coverage XML: ill-formed XML: expected `</report>`, but `</coverage>` was found"
        );
        // A wrong end tag is quoted up to its bracket, whatever is in it.
        assert_eq!(
            coverage("<report></ the\n::error::text\npassword=hunter2 >").unwrap_err(),
            "coverage XML: ill-formed XML: expected `</report>`, but `</ the ::error::text password=[REDACTED] was found"
        );
        let long = coverage(&format!("<report></{}>", "long ".repeat(500))).unwrap_err();
        assert_eq!(
            long.chars().count(),
            "coverage XML: ill-formed XML: ".len() + 200
        );
    }

    #[test]
    fn coverage_formats() {
        let lcov = "SF:a.rs\nLF:10\nLH:8\nBRF:4\nBRH:1\nend_of_record\nSF:b.rs\nLF:10\nLH:9\nend_of_record\n";
        let c = coverage(lcov).unwrap();
        assert_eq!(c.lines, 85.0);
        assert_eq!(c.branches, Some(25.0));
        let c = coverage(
            r#"<?xml version="1.0"?><coverage line-rate="0.842" branch-rate="0.5"></coverage>"#,
        )
        .unwrap();
        assert!((c.lines - 84.2).abs() < 1e-9);
        let c = coverage(r#"{"total":{"lines":{"pct":71.5},"branches":{"pct":60}}}"#).unwrap();
        assert_eq!((c.lines, c.branches), (71.5, Some(60.0)));
        let c = coverage(r#"{"data":[{"totals":{"lines":{"percent":90.1}}}]}"#).unwrap();
        assert_eq!(c.lines, 90.1);
        assert!(coverage("hello").is_err());
    }

    #[test]
    fn benchmark_and_sarif_formats() {
        let b = benchmarks(r#"[{"name":"step","unit":"ns","value":120.5},{"name":"fps","unit":"fps","value":60,"lower_is_better":false}]"#).unwrap();
        assert_eq!(b.len(), 2);
        assert!(!b[1].lower_is_better);
        let s = sarif(r#"{"runs":[{"tool":{"driver":{"name":"cargo-audit","rules":[{"id":"R1","properties":{"security-severity":"9.1"}}]}},
            "results":[{"ruleId":"R1","level":"error"},{"ruleId":"R2","level":"warning"},{"ruleId":"R3","level":"error"}]}]}"#).unwrap();
        assert_eq!(
            (s[0].critical, s[0].high, s[0].medium, s[0].low),
            (1, 1, 1, 0)
        );
    }

    #[test]
    fn diagnostics_count_without_sending_logs() {
        let d = diagnostics(
            "warning: unused variable `x`\n  --> src/a.rs:1\nerror[E0308]: mismatched types\nsrc/b.c:3:1: warning: implicit int\nnote: fine\nTOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789\n",
        );
        assert_eq!((d.errors, d.warnings), (1, 2));
        assert_eq!(d.samples.len(), 3);
    }
}
