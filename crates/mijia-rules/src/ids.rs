use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid {0}")]
pub struct InvalidId(&'static str);

// Never coerce a numeric-looking ID to a number. Legacy graph and node IDs
// are retained on read; a new node has the stricter native syntax below.
fn identifier(s: &str) -> bool {
    !s.is_empty() && s == s.trim() && !s.chars().any(char::is_control)
}

fn alphanumeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn revision(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

macro_rules! string_id {
    ($name:ident, $valid:ident) => {
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidId;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                if !$valid(&value) {
                    return Err(InvalidId(stringify!($name)));
                }
                Ok(Self(value))
            }
        }

        impl FromStr for $name {
            type Err = InvalidId;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                value.to_owned().try_into()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

string_id!(GraphId, identifier);
string_id!(NodeId, identifier);
string_id!(Did, identifier);
string_id!(Scope, identifier);
string_id!(VariableId, alphanumeric);
string_id!(ContentRevision, revision);
string_id!(LayoutRevision, revision);

impl GraphId {
    pub fn scope(&self) -> Scope {
        Scope(format!("R{self}"))
    }

    pub fn is_reservation(&self) -> bool {
        self.0.len() == 13 && self.0.bytes().all(|b| b.is_ascii_digit())
    }
}

impl NodeId {
    pub(crate) fn valid_new(value: &str) -> bool {
        alphanumeric(value)
    }

    pub fn for_edit(value: String) -> Result<Self, InvalidId> {
        if !Self::valid_new(&value) {
            return Err(InvalidId("node ID for editing"));
        }
        Ok(Self(value))
    }
}
