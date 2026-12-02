//! Closed sets from ROMA's org model
//! (https://github.com/ROMAGroup/About/blob/main/org-model.md), as enums.
//!
//! Each converts at the edge: from request text with `parse`, and to and from
//! the database through `ToSql`/`FromSql`. The stored and JSON spelling is the
//! lowercase string from `as_str`, which matches the `CHECK` constraints in
//! the migrations; renaming a variant must not change it.

use std::fmt;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::{Deserialize, Serialize};

macro_rules! text_enum {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vdoc])* #[serde(rename = $text)] $variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $text),+ }
            }

            /// Parses the stored or wire spelling. Exact, lowercase only.
            pub fn parse(s: &str) -> Option<Self> {
                match s { $($text => Some($name::$variant),)+ _ => None }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(ToSqlOutput::from(self.as_str()))
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                let s = value.as_str()?;
                $name::parse(s).ok_or_else(|| {
                    FromSqlError::Other(format!("unknown {} {s:?}", stringify!($name)).into())
                })
            }
        }
    };
}

text_enum! {
    /// Who can see a record. Entries use `studio` and `team`; software-health
    /// projects also allow `public`. (Activity rows add an `admin` level of
    /// their own, which is not a record visibility.)
    Visibility {
        /// Anyone, signed in or not.
        Public => "public",
        /// Every signed-in person.
        Studio => "studio",
        /// Members of the owning team, and anyone allowed to see every team.
        Team => "team",
    }
}

text_enum! {
    /// What a team groups people by. A `role` team is a job group (for
    /// example "Artists"), not a permission role.
    TeamKind {
        Team => "team",
        Role => "role",
        Project => "project",
    }
}

text_enum! {
    /// A person's place in one team.
    TeamRole {
        Lead => "lead",
        Member => "member",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_round_trip_and_match_the_schema() {
        for v in Visibility::ALL {
            assert_eq!(Visibility::parse(v.as_str()), Some(*v));
            assert_eq!(serde_json::to_value(v).unwrap(), v.as_str());
        }
        let stored = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            Visibility::ALL
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>(),
            stored(&["public", "studio", "team"])
        );
        assert_eq!(
            TeamKind::ALL
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>(),
            stored(&["team", "role", "project"])
        );
        assert_eq!(
            TeamRole::ALL
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>(),
            stored(&["lead", "member"])
        );
    }

    #[test]
    fn parse_is_exact() {
        assert_eq!(Visibility::parse("Studio"), None);
        assert_eq!(Visibility::parse("admin"), None);
        assert_eq!(TeamRole::parse(""), None);
    }

    #[test]
    fn database_round_trip_and_unknown_values_fail() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let v: Visibility = conn
            .query_row("SELECT ?1", [Visibility::Team], |r| r.get(0))
            .unwrap();
        assert_eq!(v, Visibility::Team);
        let bad: rusqlite::Result<TeamRole> = conn.query_row("SELECT 'owner'", [], |r| r.get(0));
        assert!(bad.is_err());
    }
}
