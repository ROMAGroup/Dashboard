//! Teams, roles and projects: groups of people with the tags they follow.
//! A team's view shows entries assigned to it plus entries carrying any tag
//! it follows. Team-only entries are visible to its members and admins.

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::CurrentUser;
use crate::db::{NEXT_TEAM, now};
use crate::error::{AppError, AppResult};
use crate::model::{TeamKind, TeamRole};
use crate::routes::entries::clean_tags;
use crate::routes::{ensure_unchanged, version};

const COLORS: &[&str] = &["ember", "moss", "tide", "iris", "sand", "rose", "slate"];

#[derive(Serialize)]
pub struct Member {
    user_id: i64,
    role: TeamRole,
}

#[derive(Serialize)]
pub struct TeamOut {
    id: i64,
    name: String,
    kind: TeamKind,
    description: String,
    color: String,
    followed_tags: Vec<String>,
    version: i64,
    members: Vec<Member>,
}

pub fn followed_tags(conn: &Connection, team_id: i64) -> AppResult<Vec<String>> {
    let raw: String = conn.query_row(
        "SELECT followed_tags FROM teams WHERE id = ?1",
        [team_id],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}

pub async fn list(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> AppResult<Json<Vec<TeamOut>>> {
    state
        .db
        .read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, kind, description, color, followed_tags, version FROM teams ORDER BY name COLLATE NOCASE",
            )?;
            let mut teams = stmt
                .query_map([], |r| {
                    let tags: String = r.get(5)?;
                    Ok(TeamOut {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        kind: r.get(2)?,
                        description: r.get(3)?,
                        color: r.get(4)?,
                        followed_tags: serde_json::from_str(&tags).unwrap_or_default(),
                        version: r.get(6)?,
                        members: vec![],
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut stmt = conn.prepare(
                "SELECT m.team_id, m.user_id, m.role FROM team_members m JOIN users u ON u.id = m.user_id
                 WHERE u.disabled = 0 ORDER BY m.role, u.name COLLATE NOCASE",
            )?;
            let members = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, Member { user_id: r.get(1)?, role: r.get(2)? })))?
                .collect::<Result<Vec<_>, _>>()?;
            for (team_id, m) in members {
                if let Some(t) = teams.iter_mut().find(|t| t.id == team_id) {
                    t.members.push(m);
                }
            }
            Ok(Json(teams))
        })
        .await
}

#[derive(Deserialize)]
pub struct TeamInput {
    name: String,
    kind: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    followed_tags: Vec<String>,
    /// The `version` the editor started from.
    #[serde(default)]
    expected_version: Option<i64>,
}

struct CleanTeam {
    name: String,
    kind: TeamKind,
    description: String,
    color: String,
    tags_json: String,
}

fn clean(input: TeamInput) -> AppResult<CleanTeam> {
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(AppError::bad("Give it a name up to 60 characters."));
    }
    let kind = TeamKind::parse(&input.kind)
        .ok_or_else(|| AppError::bad("Kind must be team, role or project."))?;
    let color = if COLORS.contains(&input.color.as_str()) {
        input.color
    } else {
        "ember".into()
    };
    let description: String = input.description.trim().chars().take(2000).collect();
    let tags = clean_tags(&input.followed_tags)?;
    Ok(CleanTeam {
        name,
        kind,
        description,
        color,
        tags_json: serde_json::to_string(&tags)?,
    })
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<TeamInput>,
) -> AppResult<Json<Value>> {
    user.require("teams.manage")?;
    let t = clean(input)?;
    state
        .db
        .write(move |conn| {
            conn.execute(
                &format!("INSERT INTO teams (id, name, kind, description, color, followed_tags, created_at) VALUES ({NEXT_TEAM}, ?1, ?2, ?3, ?4, ?5, ?6)"),
                params![t.name, t.kind, t.description, t.color, t.tags_json, now()],
            )?;
            let id = conn.last_insert_rowid();
            activity::log(conn, Some(user.id), Act {
                action: "team.created",
                entry_id: None,
                entry_kind: Some("team"),
                entry_title: &t.name,
                visibility: "studio",
                team_id: Some(id),
                detail: String::new(),
            })?;
            Ok(Json(json!({ "id": id })))
        })
        .await
}

/// Admins and the team's leads can edit a team.
pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<TeamInput>,
) -> AppResult<Json<Value>> {
    if !(user.can("teams.manage") || user.leads(id)) {
        return Err(AppError::Forbidden);
    }
    let expected = input.expected_version;
    let t = clean(input)?;
    state
        .db
        .write(move |conn| {
            ensure_unchanged(conn, "teams", "id", id, expected)?;
            let n = conn.execute(
                "UPDATE teams SET name = ?1, kind = ?2, description = ?3, color = ?4, followed_tags = ?5 WHERE id = ?6",
                params![t.name, t.kind, t.description, t.color, t.tags_json, id],
            )?;
            if n == 0 {
                return Err(AppError::NotFound);
            }
            activity::log(conn, Some(user.id), Act {
                action: "team.updated",
                entry_id: None,
                entry_kind: Some("team"),
                entry_title: &t.name,
                visibility: "studio",
                team_id: Some(id),
                detail: String::new(),
            })?;
            Ok(Json(json!({ "ok": true, "version": version(conn, "teams", "id", id)? })))
        })
        .await
}

/// Deleting a team keeps its team-only entries private: they become visible
/// to admins only, never to the whole studio.
pub async fn remove(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    user.require("teams.manage")?;
    state
        .db
        .call(move |conn| {
            let name: String =
                conn.query_row("SELECT name FROM teams WHERE id = ?1", [id], |r| r.get(0))?;
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM teams WHERE id = ?1", [id])?;
            activity::log(
                &tx,
                Some(user.id),
                Act {
                    // So that no later team gets its number: db::NEXT_TEAM.
                    team_id: Some(id),
                    ..Act::admin(
                        "team.deleted",
                        &name,
                        "Team-only entries are now visible to admins only".into(),
                    )
                },
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

#[derive(Deserialize)]
pub struct MemberInput {
    user_id: i64,
    role: String,
}

pub async fn set_member(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<MemberInput>,
) -> AppResult<Json<Value>> {
    if !(user.can("teams.manage") || user.leads(id)) {
        return Err(AppError::Forbidden);
    }
    let role = TeamRole::parse(&input.role)
        .ok_or_else(|| AppError::bad("Team role must be lead or member."))?;
    state
        .db
        .write(move |conn| {
            let team: String =
                conn.query_row("SELECT name FROM teams WHERE id = ?1", [id], |r| r.get(0))?;
            let who: String = conn.query_row(
                "SELECT name FROM users WHERE id = ?1",
                [input.user_id],
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO team_members (team_id, user_id, role) VALUES (?1, ?2, ?3)
                 ON CONFLICT(team_id, user_id) DO UPDATE SET role = excluded.role",
                params![id, input.user_id, role],
            )?;
            activity::log(
                conn,
                Some(user.id),
                Act {
                    action: "team.member",
                    entry_id: None,
                    entry_kind: Some("team"),
                    entry_title: &team,
                    visibility: "studio",
                    team_id: Some(id),
                    detail: format!(
                        "{who} is now {}",
                        match role {
                            TeamRole::Lead => "a lead",
                            TeamRole::Member => "a member",
                        }
                    ),
                },
            )?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

pub async fn remove_member(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((id, user_id)): Path<(i64, i64)>,
) -> AppResult<Json<Value>> {
    if !(user.can("teams.manage") || user.leads(id) || user.id == user_id) {
        return Err(AppError::Forbidden);
    }
    state
        .db
        .write(move |conn| {
            let team: String =
                conn.query_row("SELECT name FROM teams WHERE id = ?1", [id], |r| r.get(0))?;
            let who: String =
                conn.query_row("SELECT name FROM users WHERE id = ?1", [user_id], |r| {
                    r.get(0)
                })?;
            let n = conn.execute(
                "DELETE FROM team_members WHERE team_id = ?1 AND user_id = ?2",
                params![id, user_id],
            )?;
            if n == 0 {
                return Err(AppError::NotFound);
            }
            activity::log(
                conn,
                Some(user.id),
                Act {
                    action: "team.member_removed",
                    entry_id: None,
                    entry_kind: Some("team"),
                    entry_title: &team,
                    visibility: "studio",
                    team_id: Some(id),
                    detail: format!("{who} left the team"),
                },
            )?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}
