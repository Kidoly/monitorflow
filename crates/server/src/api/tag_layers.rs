//! Where an effective check or threshold of a server comes from once tags
//! set them too (ADR-0240). The layers are built-in, site, the server's
//! tags from the weakest, server; the "Alerts and checks" panel names the
//! tag a value comes from ("Tag databases") and the tags it won over
//! ("also set by tag linux").

use std::cmp::Reverse;
use std::collections::HashMap;

use serde::Serialize;
use uuid::Uuid;

use super::sensors::Origin;
use crate::sensor_config::Layer;

/// A tag, by ID and name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct TagRef {
    pub id: Uuid,
    pub name: String,
}

/// A stored row that sets a value: its ID, and whether it is the server's
/// own or one of a tag; neither is the site's.
#[derive(Debug, Clone, Copy)]
pub struct Setter {
    pub id: Uuid,
    pub server: bool,
    pub tag: Option<Uuid>,
}

/// Where a value comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub origin: Origin,
    /// The row in force; `None` for a built-in default.
    pub entry_id: Option<Uuid>,
    /// The tag of that row, when `origin` is a tag.
    pub tag: Option<TagRef>,
    /// The other tags that set it, the strongest first.
    pub also_set_by: Vec<TagRef>,
}

/// The tags of one server, ranked as policies apply them.
#[derive(Debug, Default)]
pub struct ServerTags {
    ranks: HashMap<Uuid, u32>,
    names: HashMap<Uuid, String>,
}

impl ServerTags {
    /// The tags `server` carries.
    pub async fn of(db: impl sqlx::PgExecutor<'_>, server: Uuid) -> Result<Self, sqlx::Error> {
        let tags: Vec<(Uuid, i16, String)> = sqlx::query_as(
            "SELECT t.id, t.priority, t.name FROM server_tags st JOIN tags t ON t.id = st.tag_id
             WHERE st.server_id = $1",
        )
        .bind(server)
        .fetch_all(db)
        .await?;
        Ok(Self::new(tags))
    }

    /// `tag` alone, for what it brings to a server without other tags
    /// (ADR-0240); empty for a tag that does not exist.
    pub async fn only(db: impl sqlx::PgExecutor<'_>, tag: Uuid) -> Result<Self, sqlx::Error> {
        let tags: Vec<(Uuid, i16, String)> =
            sqlx::query_as("SELECT id, priority, name FROM tags WHERE id = $1")
                .bind(tag)
                .fetch_all(db)
                .await?;
        Ok(Self::new(tags))
    }

    /// From `(id, priority, name)` of each tag.
    pub fn new(tags: Vec<(Uuid, i16, String)>) -> Self {
        let ranks = crate::tags::ranks(tags.iter().map(|(id, p, n)| (*id, *p, n.as_str())));
        let names = tags.into_iter().map(|(id, _, name)| (id, name)).collect();
        Self { ranks, names }
    }

    /// The layer of a row of the server, its site or one of its tags.
    pub fn layer(&self, server: bool, tag: Option<Uuid>) -> Layer {
        Layer::of(server, tag, &self.ranks)
    }

    fn tag(&self, id: Uuid) -> TagRef {
        TagRef {
            id,
            name: self.names.get(&id).cloned().unwrap_or_default(),
        }
    }

    /// Where a value `setters` set comes from: the server's row, else the
    /// strongest tag's, else the site's, else the built-in default.
    pub fn source(&self, setters: &[Setter]) -> Source {
        let mut tags: Vec<Uuid> = setters
            .iter()
            .filter(|s| !s.server)
            .filter_map(|s| s.tag)
            .collect();
        tags.sort_by_key(|tag| Reverse(self.layer(false, Some(*tag))));
        let row = |tag: Option<Uuid>| {
            setters
                .iter()
                .find(|s| !s.server && s.tag == tag)
                .map(|s| s.id)
        };
        let (origin, entry_id, winner) = match setters.iter().find(|s| s.server) {
            Some(server) => (Origin::Server, Some(server.id), None),
            None => match tags.first() {
                Some(tag) => (Origin::Tag, row(Some(*tag)), Some(*tag)),
                None => match row(None) {
                    Some(site) => (Origin::Site, Some(site), None),
                    None => (Origin::Default, None, None),
                },
            },
        };
        Source {
            origin,
            entry_id,
            tag: winner.map(|id| self.tag(id)),
            also_set_by: tags
                .into_iter()
                .filter(|tag| Some(*tag) != winner)
                .map(|id| self.tag(id))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn tags() -> ServerTags {
        ServerTags::new(vec![
            (id(1), 50, "linux".into()),
            (id(2), 70, "databases".into()),
        ])
    }

    fn of_tag(row: u128, tag: u128) -> Setter {
        Setter {
            id: id(row),
            server: false,
            tag: Some(id(tag)),
        }
    }

    #[test]
    fn the_strongest_tag_sets_it_and_names_the_others() {
        let site = Setter {
            id: id(10),
            server: false,
            tag: None,
        };
        let source = tags().source(&[of_tag(11, 1), site, of_tag(12, 2)]);
        assert_eq!(source.origin, Origin::Tag);
        assert_eq!(source.entry_id, Some(id(12)));
        assert_eq!(source.tag.unwrap().name, "databases");
        assert_eq!(
            source.also_set_by,
            [TagRef {
                id: id(1),
                name: "linux".into()
            }]
        );
    }

    #[test]
    fn the_server_wins_and_the_site_comes_before_the_default() {
        let server = Setter {
            id: id(20),
            server: true,
            tag: None,
        };
        let source = tags().source(&[of_tag(11, 1), server]);
        assert_eq!(
            (source.origin, source.entry_id),
            (Origin::Server, Some(id(20)))
        );
        assert_eq!(source.also_set_by.len(), 1);
        let site = Setter {
            id: id(10),
            server: false,
            tag: None,
        };
        assert_eq!(tags().source(&[site]).origin, Origin::Site);
        let none = tags().source(&[]);
        assert_eq!(
            (none.origin, none.entry_id, none.tag),
            (Origin::Default, None, None)
        );
    }
}
