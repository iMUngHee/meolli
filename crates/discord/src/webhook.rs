//! Posts under a session's own name through one webhook of the served channel.

use std::fmt;
use std::sync::PoisonError;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{DiscordClient, Error, Receipt, Snowflake, User, marker, mention_settings};

const NAME: &str = "meolli";
/// The kind of webhook that posts messages.
const INCOMING: u8 = 1;
const UNKNOWN_WEBHOOK: u64 = 10_015;
/// Emojis of the application that serve as the sessions' avatars. Discord takes an avatar
/// only as an address, and an emoji's address never expires.
const FACES: [&str; 8] = [
    "meolli_teal",
    "meolli_ochre",
    "meolli_clay",
    "meolli_rose",
    "meolli_sky",
    "meolli_moss",
    "meolli_plum",
    "meolli_stone",
];

/// The channel's webhook. Whoever has its token can post in the channel.
#[derive(Clone)]
pub(crate) struct Hook {
    id: Snowflake,
    token: String,
}

impl fmt::Debug for Hook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hook")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Listed {
    id: Snowflake,
    #[serde(rename = "type")]
    kind: u8,
    token: Option<String>,
    user: Option<User>,
}

#[derive(Deserialize)]
struct Application {
    id: Snowflake,
}

#[derive(Deserialize)]
struct Emojis {
    items: Vec<Emoji>,
}

#[derive(Deserialize)]
struct Emoji {
    id: Snowflake,
    name: String,
}

impl DiscordClient {
    /// Creates a message under a session's name in the served channel or one of its threads.
    ///
    /// Discord has no nonce for this, so nothing recognizes a repeated request.
    ///
    /// # Errors
    /// A direct message channel, a privacy refusal, invalid body, Discord rejection or
    /// uncertain create.
    pub fn speak_in(&self, place: Snowflake, body: &Value, name: &str) -> Result<Receipt, Error> {
        marker(body)?;
        let hook = self.hook()?;
        let mut fields = body.as_object().ok_or(Error::MissingMarker)?.clone();
        fields
            .entry("allowed_mentions")
            .or_insert_with(mention_settings);
        fields.insert("username".into(), json!(name));
        if let Some(face) = self.face(name) {
            fields.insert("avatar_url".into(), json!(face));
        }
        let mut query = self.thread_query(place);
        query.push(("wait", "true".into()));
        let path = format!("/webhooks/{}/{}", hook.id, hook.token);
        let result = self.mutate(place, &Method::POST, &path, &query, &Value::Object(fields));
        if let Err(Error::Http {
            code: Some(UNKNOWN_WEBHOOK),
            ..
        }) = result
        {
            *self.hook.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
        Ok(Receipt { id: result?.id })
    }

    /// Edits a message posted with [`speak_in`](Self::speak_in), which the bot itself cannot.
    ///
    /// # Errors
    /// A changed marker, a privacy refusal, Discord rejection or transport failure.
    pub fn edit_spoken(
        &self,
        place: Snowflake,
        id: Snowflake,
        sent: u32,
        body: &Value,
    ) -> Result<Receipt, Error> {
        if marker(body)? != sent {
            return Err(Error::ChangedMarker);
        }
        let hook = self.hook()?;
        let path = format!("/webhooks/{}/{}/messages/{id}", hook.id, hook.token);
        self.edit_at(place, id, &path, &self.thread_query(place), body)
    }

    /// The webhook, as a message names its author.
    ///
    /// # Errors
    /// Discord refuses to list the webhooks, or a transport failure.
    pub fn hook_id(&self) -> Result<Option<Snowflake>, Error> {
        Ok(self.find_hook()?.map(|hook| hook.id))
    }

    fn thread_query(&self, place: Snowflake) -> Vec<(&'static str, String)> {
        if place == self.home_channel() {
            Vec::new()
        } else {
            vec![("thread_id", place.to_string())]
        }
    }

    fn hook(&self) -> Result<Hook, Error> {
        if let Some(hook) = self.find_hook()? {
            return Ok(hook);
        }
        let home = self.home_channel();
        let made: Listed = self.request(
            &Method::POST,
            &format!("/channels/{home}/webhooks"),
            &[],
            Some(&json!({"name":NAME})),
        )?;
        let hook = Hook {
            id: made.id,
            token: made.token.ok_or(Error::InvalidResponse)?,
        };
        self.keep_hook(&hook);
        Ok(hook)
    }

    fn find_hook(&self) -> Result<Option<Hook>, Error> {
        let known = self
            .hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if known.is_some() {
            return Ok(known);
        }
        let bot = self.bot_id()?;
        let listed: Vec<Listed> =
            self.get(&format!("/channels/{}/webhooks", self.home_channel()))?;
        let own = listed
            .into_iter()
            .filter(|hook| hook.kind == INCOMING)
            .filter(|hook| hook.user.as_ref().is_some_and(|user| user.id == bot))
            .find_map(|hook| {
                Some(Hook {
                    id: hook.id,
                    token: hook.token?,
                })
            });
        if let Some(hook) = &own {
            self.keep_hook(hook);
        }
        Ok(own)
    }

    fn keep_hook(&self, hook: &Hook) {
        *self.hook.lock().unwrap_or_else(PoisonError::into_inner) = Some(hook.clone());
    }

    /// The avatar that a name always gets. None shows the webhook's own.
    fn face(&self, name: &str) -> Option<String> {
        let faces = match self.faces.get() {
            Some(faces) => faces,
            None => match self.find_faces() {
                Ok(faces) => self.faces.get_or_init(|| faces),
                Err(error) => {
                    tracing::debug!(reason = %error, "Discord avatars are not available");
                    return None;
                }
            },
        };
        let sum = name.bytes().fold(0_usize, |sum, byte| {
            sum.wrapping_mul(31).wrapping_add(byte.into())
        });
        let face = faces.get(sum.checked_rem(faces.len())?)?;
        Some(format!(
            "https://cdn.discordapp.com/emojis/{face}.png?size=128"
        ))
    }

    fn find_faces(&self) -> Result<Vec<Snowflake>, Error> {
        let app: Application = self.get("/applications/@me")?;
        let emojis: Emojis = self.get(&format!("/applications/{}/emojis", app.id))?;
        Ok(FACES
            .iter()
            .filter_map(|face| emojis.items.iter().find(|emoji| emoji.name == *face))
            .map(|emoji| emoji.id)
            .collect())
    }
}
