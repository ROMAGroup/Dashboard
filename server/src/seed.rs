//! Fake sample data for local development and screenshots. Every name,
//! email and number here is invented. Never point this at a real database:
//! it refuses to run unless the database is empty.

use chrono::{Duration, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::crypto;
use crate::db::{now, ts};
use crate::error::{AppError, AppResult};

pub struct SeededUser {
    pub email: String,
    pub password: String,
    pub role: &'static str,
}

fn day(offset: i64) -> String {
    (Utc::now() + Duration::days(offset))
        .format("%Y-%m-%d")
        .to_string()
}

/// Local 17:00 UTC-ish start times keep demo meetings in a sane evening slot.
fn at(offset_days: i64, hour: u32) -> String {
    let d = (Utc::now() + Duration::days(offset_days)).date_naive();
    ts(d.and_hms_opt(hour, 0, 0).unwrap().and_utc())
}

struct E<'a> {
    kind: &'a str,
    title: &'a str,
    body: &'a str,
    start: Option<String>,
    end: Option<String>,
    all_day: bool,
    status: &'a str,
    progress: Option<i64>,
    pinned: bool,
    team: Option<i64>,
    private: bool,
    info_type: Option<i64>,
    data: Value,
    tags: &'a [&'a str],
    by: i64,
}

impl Default for E<'_> {
    fn default() -> Self {
        E {
            kind: "note",
            title: "",
            body: "",
            start: None,
            end: None,
            all_day: false,
            status: "",
            progress: None,
            pinned: false,
            team: None,
            private: false,
            info_type: None,
            data: json!({}),
            tags: &[],
            by: 1,
        }
    }
}

fn entry(conn: &Connection, e: E<'_>) -> AppResult<i64> {
    let created = ts(Utc::now() - Duration::days(3));
    conn.execute(
        "INSERT INTO entries (kind, title, body, date_start, date_end, all_day, status, progress, pinned, visibility,
            team_id, info_type_id, data, created_by, created_at, updated_by, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?14, ?15)",
        params![
            e.kind, e.title, e.body, e.start, e.end, e.all_day, e.status, e.progress, e.pinned,
            if e.private { "team" } else { "studio" }, e.team, e.info_type, e.data.to_string(), e.by, created
        ],
    )?;
    let id = conn.last_insert_rowid();
    for t in e.tags {
        conn.execute(
            "INSERT INTO entry_tags (entry_id, tag) VALUES (?1, ?2)",
            params![id, t],
        )?;
    }
    conn.execute(
        "INSERT INTO activity (at, actor_id, action, entry_id, entry_kind, entry_title, visibility, team_id, detail)
         VALUES (?1, ?2, 'entry.created', ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            created, e.by, id, e.kind, e.title, if e.private { "team" } else { "studio" }, e.team,
            format!("Added a {}", e.kind)
        ],
    )?;
    Ok(id)
}

pub fn seed_demo(conn: &mut Connection) -> AppResult<Vec<SeededUser>> {
    let has: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM users)", [], |r| r.get(0))?;
    if has {
        return Err(AppError::bad(
            "The database already has accounts. Demo data only goes into an empty database.",
        ));
    }
    let tx = conn.transaction()?;
    let n = now();
    let people = [
        ("Avery Stone", "avery@studio.example", "admin", "Producer"),
        (
            "Jun Park",
            "jun@studio.example",
            "member",
            "Engine programmer",
        ),
        (
            "Sol Rivera",
            "sol@studio.example",
            "member",
            "Character artist",
        ),
        ("Kit Marsh", "kit@studio.example", "lead", "Game designer"),
        ("Remy Okafor", "remy@studio.example", "viewer", "Advisor"),
    ];
    // An example custom role.
    tx.execute(
        "INSERT INTO roles (key, name, description, permissions, builtin, created_at) VALUES ('lead', 'Lead', ?1, ?2, 0, ?3)",
        params![
            "A member who also runs teams and sees every team's private entries.",
            r#"["entries.create","entries.edit","entries.archive","entries.view_all","comments.add","readings.log","teams.manage"]"#,
            n
        ],
    )?;
    let mut out = vec![];
    for (name, email, role, title) in people {
        let pw = crypto::random_token()[..16].to_string();
        tx.execute(
            "INSERT INTO users (email, name, role, password_hash, title, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![email, name, role, crypto::hash_password(&pw)?, title, n],
        )?;
        out.push(SeededUser {
            email: email.into(),
            password: pw,
            role,
        });
    }

    // Positions: the studio lead seat (from the migration) and two more.
    let ago = |days: i64| ts(chrono::Utc::now() - chrono::Duration::days(days));
    let ahead = |days: i64| ts(chrono::Utc::now() + chrono::Duration::days(days));
    tx.execute(
        "UPDATE positions SET permissions = ?1 WHERE key = 'studio-lead'",
        [r#"["governance.manage","governance.appoint","governance.propose"]"#],
    )?;
    tx.execute(
        "INSERT INTO bodies (id, name, kind, description, quorum_pct, threshold_pct, window_days, created_at,
           parent_id, reg_threshold_pct) VALUES
         (1, 'Board', 'board', 'Votes on the studio''s big decisions, weighing consumers'' and shareholders'' interests.', 50, 50, 7, ?1, NULL, 67),
         (2, 'Art council', 'council', 'Sets how art is made and reviewed, under the Board.', 50, 50, 5, ?1, 1, 50)",
        [&n],
    )?;
    tx.execute(
        "INSERT INTO positions (key, name, description, seats, permissions, term_days, created_at) VALUES
         ('art-director', 'Art director', 'Owns the look of the game and signs off on art.', 1, ?1, 365, ?3),
         ('board-member', 'Board member', 'One of the people who vote on the studio''s big decisions.', 3, ?2, 730, ?3)",
        params![
            r#"["entries.view_all"]"#,
            r#"["entries.view_all"]"#,
            n
        ],
    )?;
    for (key, user, start, ends) in [
        ("studio-lead", 1, ago(300), None),
        ("art-director", 3, ago(355), Some(ahead(10))),
        ("board-member", 1, ago(200), Some(ahead(530))),
        ("board-member", 4, ago(200), Some(ahead(530))),
    ] {
        tx.execute(
            "INSERT INTO position_terms (position_key, user_id, started_at, ends_at, how, appointed_by)
             VALUES (?1, ?2, ?3, ?4, 'appointed', 1)",
            params![key, user, start, ends],
        )?;
    }
    tx.execute(
        "INSERT INTO position_terms (position_key, user_id, started_at, ended_at, how, appointed_by, ended_by, end_reason)
         VALUES ('board-member', 2, ?1, ?2, 'appointed', 1, 1, 'Stepped down to focus on the engine')",
        params![ago(400), ago(200)],
    )?;
    tx.execute(
        "UPDATE positions SET body_id = 1 WHERE key = 'board-member'",
        [],
    )?;
    tx.execute(
        "UPDATE positions SET body_id = 2 WHERE key = 'art-director'",
        [],
    )?;
    // Motions: one decided, one waiting for Avery's vote.
    tx.execute(
        "INSERT INTO motions (id, body_id, title, text, kind, proposer_id, visibility, status, created_at,
           opened_at, closes_at, decided_at, quorum_pct, threshold_pct, electorate, yes, no, abstain, outcome)
         VALUES (1, 1, 'Hold a playtest every second Friday', 'Everyone plays the current build together for an hour.',
           'general', 4, 'studio', 'passed', ?1, ?1, ?2, ?3, 50, 50, '[1,4]', 2, 0, 0,
           'Passed (2 yes, 0 no, 0 abstained; needed more yes than no).')",
        params![ago(30), ago(23), ago(29)],
    )?;
    tx.execute(
        "INSERT INTO votes (motion_id, user_id, choice, at) VALUES (1, 1, 'yes', ?1), (1, 4, 'yes', ?1)",
        [ago(29)],
    )?;
    tx.execute(
        "INSERT INTO motions (id, body_id, title, text, kind, position_key, user_id, proposer_id, visibility,
           status, created_at, opened_at, closes_at, quorum_pct, threshold_pct, electorate)
         VALUES (2, 1, 'Seat Sol on the Board', 'Sol has led art reviews all year; the third seat is empty.',
           'appoint', 'board-member', 3, 4, 'studio', 'open', ?1, ?1, ?2, 50, 50, '[1,4]')",
        params![ago(2), ahead(5)],
    )?;
    tx.execute(
        "INSERT INTO votes (motion_id, user_id, choice, at) VALUES (2, 4, 'yes', ?1)",
        [ago(1)],
    )?;
    // Regulations: R-1 amended once, R-2 as adopted. Each change came from
    // a passed motion.
    let crunch1 = "Nobody works more than **45 hours** in a week.\n\nOvertime is never expected and never counted for or against anyone.";
    let crunch2 = "Nobody works more than **40 hours** in a week.\n\nOvertime is never expected and never counted for or against anyone. Anyone may call a rest day before a milestone.";
    let assets = "Only use art, sound and fonts the studio has a written licence for.\n\nKeep the licence next to the file in the asset library.";
    tx.execute(
        "INSERT INTO regulations (id, number, title, adopted_at, body_id) VALUES
           (1, 1, 'Crunch limit', ?1, 1), (2, 2, 'Licensed assets', ?2, 1), (3, 3, 'Art review', ?3, 2)",
        params![ago(117), ago(87), ago(40)],
    )?;
    for (id, title, kind, rid, rtitle, rtext, base, days) in [
        (
            3,
            "Adopt a crunch limit",
            "adopt",
            None,
            "Crunch limit",
            crunch1,
            None,
            120,
        ),
        (
            4,
            "Licensed assets only",
            "adopt",
            None,
            "Licensed assets",
            assets,
            None,
            90,
        ),
        (
            5,
            "Lower the crunch limit to 40 hours",
            "amend",
            Some(1),
            "Crunch limit",
            crunch2,
            Some(1),
            20,
        ),
    ] {
        tx.execute(
            "INSERT INTO motions (id, body_id, title, kind, proposer_id, status, created_at, opened_at, closes_at,
               decided_at, quorum_pct, threshold_pct, electorate, yes, no, abstain, outcome,
               regulation_id, reg_title, reg_text, reg_base_version)
             VALUES (?1, 1, ?2, ?3, 1, 'passed', ?4, ?4, ?5, ?5, 50, 67, '[1,4]', 2, 0, 0,
               'Passed (2 yes, 0 no, 0 abstained; needed two thirds yes).', ?6, ?7, ?8, ?9)",
            params![id, title, kind, ago(days), ago(days - 3), rid, rtitle, rtext, base],
        )?;
        tx.execute(
            "INSERT INTO votes (motion_id, user_id, choice, at) VALUES (?1, 1, 'yes', ?2), (?1, 4, 'yes', ?2)",
            params![id, ago(days - 1)],
        )?;
    }
    tx.execute(
        "INSERT INTO regulation_versions (regulation_id, version, title, text, motion_id, effective_at) VALUES
           (1, 1, 'Crunch limit', ?1, 3, ?4), (2, 1, 'Licensed assets', ?2, 4, ?5), (1, 2, 'Crunch limit', ?3, 5, ?6)",
        params![crunch1, assets, crunch2, ago(117), ago(87), ago(17)],
    )?;
    // The Art council adopts its own regulation by its own rule (a simple
    // majority), binding itself and anything below it.
    let review = "Every new character and environment gets an art review before it goes into the game.\n\nThe art director runs it; anyone on the Art council may ask for one.";
    tx.execute(
        "INSERT INTO motions (id, body_id, title, kind, proposer_id, status, created_at, opened_at, closes_at,
           decided_at, quorum_pct, threshold_pct, electorate, yes, no, abstain, outcome, reg_title, reg_text)
         VALUES (6, 2, 'Review art before it goes in', 'adopt', 3, 'passed', ?1, ?1, ?2, ?2, 50, 50, '[3]', 1, 0, 0,
           'Passed (1 yes, 0 no, 0 abstained; needed more yes than no).', 'Art review', ?3)",
        params![ago(42), ago(40), review],
    )?;
    tx.execute(
        "INSERT INTO votes (motion_id, user_id, choice, at) VALUES (6, 3, 'yes', ?1)",
        [ago(41)],
    )?;
    tx.execute(
        "INSERT INTO regulation_versions (regulation_id, version, title, text, motion_id, effective_at)
         VALUES (3, 1, 'Art review', ?1, 6, ?2)",
        params![review, ago(40)],
    )?;

    // Their members see private history only from after a team was made.
    let before = ts(chrono::Utc::now() - chrono::Duration::days(365));
    let team = |name: &str, kind: &str, desc: &str, color: &str, tags: Value| -> AppResult<i64> {
        tx.execute(
            "INSERT INTO teams (name, kind, description, color, followed_tags, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![name, kind, desc, color, tags.to_string(), before],
        )?;
        Ok(tx.last_insert_rowid())
    };
    let eng = team(
        "Engine",
        "team",
        "Renderer, tools and the build pipeline.",
        "tide",
        json!(["engine", "build", "perf"]),
    )?;
    let art = team(
        "Art",
        "team",
        "Characters, environments and the look of the game.",
        "rose",
        json!(["art", "style"]),
    )?;
    let design = team(
        "Design",
        "role",
        "Mechanics, levels and how the game feels.",
        "moss",
        json!(["design", "playtest"]),
    )?;
    let slice = team(
        "Vertical slice",
        "project",
        "Everything needed for one polished, playable level.",
        "ember",
        json!(["vertical-slice"]),
    )?;
    for (t, u, r) in [
        (eng, 2, "lead"),
        (eng, 4, "member"),
        (art, 3, "lead"),
        (design, 4, "lead"),
        (design, 3, "member"),
        (slice, 1, "lead"),
        (slice, 2, "member"),
        (slice, 3, "member"),
        (slice, 4, "member"),
    ] {
        tx.execute(
            "INSERT INTO team_members (team_id, user_id, role) VALUES (?1, ?2, ?3)",
            params![t, u, r],
        )?;
    }

    let info = |name: &str, desc: &str, fields: Value| -> AppResult<i64> {
        tx.execute(
            "INSERT INTO info_types (name, description, fields, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![name, desc, fields.to_string(), n],
        )?;
        Ok(tx.last_insert_rowid())
    };
    let tools = info(
        "Tools and licences",
        "Software we use, who owns the seat and when it renews.",
        json!([
            { "key": "vendor", "label": "Vendor", "type": "text" },
            { "key": "plan", "label": "Plan", "type": "select", "options": ["Free", "Paid", "Trial"] },
            { "key": "renews", "label": "Renews", "type": "date" },
            { "key": "owner", "label": "Seat owner", "type": "person" },
            { "key": "link", "label": "Link", "type": "url" }
        ]),
    )?;
    let refs = info(
        "Reference games",
        "Games we study, and what we take from each.",
        json!([
            { "key": "genre", "label": "Genre", "type": "text" },
            { "key": "lesson", "label": "What we take from it", "type": "longtext" },
            { "key": "played", "label": "Whole team has played it", "type": "checkbox" }
        ]),
    )?;

    entry(
        &tx,
        E {
            kind: "note",
            title: "How we use this dashboard",
            body: "Everything the studio needs to see goes here.\n\n- **Notes** for decisions in progress and things to remember.\n- **Meetings** with agenda before and outcomes after.\n- **Goals** with key results, so progress updates itself.\n- **Monitors** for numbers we watch week to week.\n\nUse tags so the right team sees it in their view.",
            pinned: true,
            tags: &["process"],
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "note",
            title: "Art direction: readable at a glance",
            body: "Silhouettes first, colour second. Every enemy should be identifiable from its outline at 64px tall.\n\nPalette is limited to 24 colours until the slice ships.",
            tags: &["art", "style", "vertical-slice"],
            team: Some(art),
            by: 3,
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "note",
            title: "Engine: frame budget draft",
            body: "Target 16.6 ms on the min-spec laptop.\n\n| System | Budget |\n|---|---|\n| Render | 8 ms |\n| Simulation | 4 ms |\n| Audio | 1 ms |\n| Headroom | 3.6 ms |",
            tags: &["engine", "perf"],
            team: Some(eng),
            private: true,
            by: 2,
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "note",
            title: "Playtest feedback round 1",
            body: "Five testers. Jumping felt floaty to four of them. Nobody found the second exit.\n\nNext: shorten coyote time, add a light near the exit.",
            tags: &["design", "playtest"],
            team: Some(design),
            by: 4,
            ..Default::default()
        },
    )?;

    let standup = |offset: i64| E {
        kind: "meeting",
        title: "Weekly sync",
        body: "1. What shipped\n2. What's blocked\n3. Next week's focus",
        start: Some(at(offset, 18)),
        end: Some(at(offset, 19)),
        status: "scheduled",
        data: json!({ "location": "Voice channel", "link": "https://meet.example/weekly", "attendees": [1, 2, 3, 4], "action_items": [], "outcome": "" }),
        tags: &["process"],
        ..Default::default()
    };
    let past = entry(&tx, standup(-6))?;
    tx.execute(
        "UPDATE entries SET data = ?1 WHERE id = ?2",
        params![json!({ "location": "Voice channel", "link": "https://meet.example/weekly", "attendees": [1, 2, 3, 4], "outcome": "Agreed to lock the core loop before any new mechanics.", "action_items": [{ "text": "Write the core loop one-pager", "done": true, "owner": 4 }, { "text": "Profile the tile renderer", "done": false, "owner": 2 }] }).to_string(), past],
    )?;
    entry(&tx, standup(1))?;
    entry(&tx, standup(8))?;
    entry(
        &tx,
        E {
            kind: "meeting",
            title: "Art review: enemy silhouettes",
            start: Some(at(3, 20)),
            end: Some(at(3, 21)),
            status: "scheduled",
            data: json!({ "location": "", "link": "", "attendees": [3, 4], "action_items": [], "outcome": "" }),
            tags: &["art"],
            team: Some(art),
            by: 3,
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "event",
            title: "Weekend game jam",
            body: "Practice jam. Theme announced Friday night.",
            start: Some(day(10)),
            end: Some(day(12)),
            all_day: true,
            status: "scheduled",
            data: json!({ "location": "Online", "link": "", "attendees": [], "action_items": [], "outcome": "" }),
            tags: &["community"],
            ..Default::default()
        },
    )?;

    entry(
        &tx,
        E {
            kind: "milestone",
            title: "Concept locked",
            start: Some(day(-12)),
            all_day: true,
            status: "done",
            tags: &["design"],
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "milestone",
            title: "First playable prototype",
            start: Some(day(24)),
            all_day: true,
            status: "planned",
            tags: &["vertical-slice"],
            team: Some(slice),
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "milestone",
            title: "Vertical slice",
            start: Some(day(90)),
            all_day: true,
            status: "planned",
            tags: &["vertical-slice"],
            team: Some(slice),
            ..Default::default()
        },
    )?;

    let g1 = entry(
        &tx,
        E {
            kind: "goal",
            title: "Playable prototype of the core loop",
            body: "Move, fight, loot, return to camp. Ugly is fine.",
            end: Some(day(24)),
            all_day: true,
            status: "on_track",
            progress: Some(50),
            data: json!({ "owner": 4, "key_results": [{ "text": "Player movement feels right to 4 of 5 testers", "done": true }, { "text": "One enemy type with 3 attacks", "done": true }, { "text": "Loot drops and inventory", "done": false }, { "text": "Camp scene with save", "done": false }] }),
            tags: &["vertical-slice", "design"],
            team: Some(slice),
            by: 4,
            ..Default::default()
        },
    )?;
    let g2 = entry(
        &tx,
        E {
            kind: "goal",
            title: "Engine renders 10k tiles at 60 fps",
            end: Some(day(14)),
            all_day: true,
            status: "at_risk",
            progress: Some(33),
            data: json!({ "owner": 2, "key_results": [{ "text": "Batch tile draws", "done": true }, { "text": "Texture atlas", "done": false }, { "text": "Culling off-screen chunks", "done": false }] }),
            tags: &["engine", "perf"],
            team: Some(eng),
            by: 2,
            ..Default::default()
        },
    )?;
    tx.execute(
        "UPDATE entries SET parent_id = ?1 WHERE id = ?2",
        params![g1, g2],
    )?;
    entry(
        &tx,
        E {
            kind: "goal",
            title: "Grow the community to 500 people",
            end: Some(day(120)),
            all_day: true,
            status: "not_started",
            progress: Some(0),
            data: json!({ "owner": 1, "key_results": [] }),
            tags: &["community"],
            ..Default::default()
        },
    )?;

    let m1 = entry(
        &tx,
        E {
            kind: "monitor",
            title: "Community server members",
            data: json!({ "unit": "people", "target": 500.0, "warn_below": null, "warn_above": null, "source_url": "" }),
            tags: &["community"],
            ..Default::default()
        },
    )?;
    let m2 = entry(
        &tx,
        E {
            kind: "monitor",
            title: "Build size",
            data: json!({ "unit": "MB", "target": 200.0, "warn_below": null, "warn_above": 250.0, "source_url": "" }),
            tags: &["engine", "build"],
            team: Some(eng),
            by: 2,
            ..Default::default()
        },
    )?;
    let m3 = entry(
        &tx,
        E {
            kind: "monitor",
            title: "Frame time on min-spec",
            data: json!({ "unit": "ms", "target": 16.6, "warn_below": null, "warn_above": 16.6, "source_url": "" }),
            tags: &["engine", "perf"],
            team: Some(eng),
            by: 2,
            ..Default::default()
        },
    )?;
    let series: [(i64, &[f64]); 3] = [
        (m1, &[41.0, 48.0, 52.0, 61.0, 64.0, 70.0, 83.0, 91.0]),
        (
            m2,
            &[180.0, 184.0, 190.0, 201.0, 214.0, 232.0, 248.0, 262.0],
        ),
        (m3, &[24.1, 22.8, 21.5, 19.9, 18.2, 17.4, 17.9, 17.1]),
    ];
    for (id, vals) in series {
        for (i, v) in vals.iter().enumerate() {
            let when = ts(Utc::now() - Duration::days(7 * (vals.len() - i) as i64 - 3));
            tx.execute(
                "INSERT INTO readings (entry_id, value, at, created_by) VALUES (?1, ?2, ?3, 1)",
                params![id, v, when],
            )?;
        }
    }

    entry(
        &tx,
        E {
            kind: "info",
            title: "Version control host",
            info_type: Some(tools),
            data: json!({ "values": { "vendor": "Example Git Host", "plan": "Free", "owner": 2, "link": "https://git.example" } }),
            tags: &["engine"],
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "info",
            title: "Pixel art editor",
            info_type: Some(tools),
            data: json!({ "values": { "vendor": "Example Software", "plan": "Paid", "renews": day(40), "owner": 3, "link": "https://pixels.example" } }),
            tags: &["art"],
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "info",
            title: "A cosy farming game",
            info_type: Some(refs),
            data: json!({ "values": { "genre": "Life sim", "lesson": "Every day ends with a clear summary of what you achieved.", "played": true } }),
            tags: &["design"],
            ..Default::default()
        },
    )?;
    entry(
        &tx,
        E {
            kind: "info",
            title: "A tight roguelite",
            info_type: Some(refs),
            data: json!({ "values": { "genre": "Action roguelite", "lesson": "Short runs, permanent unlocks, readable telegraphs.", "played": false } }),
            tags: &["design"],
            ..Default::default()
        },
    )?;

    tx.execute(
        "INSERT INTO comments (entry_id, user_id, body, created_at) VALUES (?1, 2, 'Atlas work starts Monday. Culling might slip a week.', ?2)",
        params![g2, n],
    )?;
    tx.commit()?;
    crate::health::seed::seed(conn, slice)?;
    crate::sourcecontrol::seed::seed(conn)?;
    crate::agents::store_unverified(
        conn,
        &crate::agents::demo(chrono::Utc::now()),
        chrono::Utc::now(),
    )?;
    Ok(out)
}
