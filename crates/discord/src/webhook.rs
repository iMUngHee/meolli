//! Posts under a session's own name through one webhook in each channel.

use std::collections::HashMap;
use std::fmt;
use std::sync::{MutexGuard, PoisonError};

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    ChannelKind, DiscordClient, Error, Outgoing, Receipt, Snowflake, User, marker, new_message,
};

const NAME: &str = "meolli";
/// The kind of webhook that posts messages.
const INCOMING: u8 = 1;
const UNKNOWN_WEBHOOK: u64 = 10_015;
/// Emojis of the application that serve as the sessions' avatars. Discord takes an avatar
/// only as an address, and an emoji's address never expires.
const FACES: [(&str, &[u8]); 8] = [
    ("meolli_teal", include_bytes!("../assets/faces/teal.png")),
    ("meolli_ochre", include_bytes!("../assets/faces/ochre.png")),
    ("meolli_clay", include_bytes!("../assets/faces/clay.png")),
    ("meolli_rose", include_bytes!("../assets/faces/rose.png")),
    ("meolli_sky", include_bytes!("../assets/faces/sky.png")),
    ("meolli_moss", include_bytes!("../assets/faces/moss.png")),
    ("meolli_plum", include_bytes!("../assets/faces/plum.png")),
    ("meolli_stone", include_bytes!("../assets/faces/stone.png")),
];

/// The channel's webhook. Whoever has its token can post in the channel.
#[derive(Clone)]
pub(crate) struct Hook {
    id: Snowflake,
    token: String,
}

/// A session's name and avatar, and the webhook that shows them.
#[derive(Debug)]
pub struct Voice {
    hook: Hook,
    name: String,
    face: Option<String>,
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
struct Dressed {
    avatar: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Application {
    pub(crate) id: Snowflake,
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
    /// Finds what a session needs to post in a place under its name.
    ///
    /// # Errors
    /// A direct message channel, which has no webhooks, a Discord rejection or a transport
    /// failure.
    pub fn voice(&self, place: Snowflake, name: &str) -> Result<Voice, Error> {
        let known = self.known(place).map(|served| served.kind);
        if known.map_or_else(|| self.verify_place(place), Ok)? == ChannelKind::DirectMessage {
            return Err(Error::Privacy("a webhook cannot post in a direct message"));
        }
        Ok(Voice {
            hook: self.hook(self.channel_of(place)?)?,
            name: name.into(),
            face: self.face(name),
        })
    }

    /// Creates a message under a session's name in a channel or thread.
    ///
    /// Discord has no nonce for this, so nothing recognizes a repeated request.
    ///
    /// # Errors
    /// A privacy refusal, invalid body, Discord rejection or uncertain create.
    pub fn speak_in<'a>(
        &self,
        place: Snowflake,
        message: impl Into<Outgoing<'a>>,
        voice: &Voice,
    ) -> Result<Receipt, Error> {
        let message = message.into();
        let mut body = new_message(message)?;
        body["username"] = json!(voice.name);
        if let Some(face) = &voice.face {
            body["avatar_url"] = json!(face);
        }
        let message = Outgoing {
            body: &body,
            ..message
        };
        let mut query = self.thread_query(place)?;
        query.push(("wait", "true".into()));
        let path = format!("/webhooks/{}/{}", voice.hook.id, voice.hook.token);
        let result = self.mutate(place, &Method::POST, &path, &query, message);
        self.forget_lost_hook(&voice.hook, &result);
        result
    }

    /// Edits a message posted with [`speak_in`](Self::speak_in), which the bot itself cannot.
    ///
    /// # Errors
    /// A changed marker, a privacy refusal, Discord rejection or transport failure.
    pub fn edit_spoken<'a>(
        &self,
        place: Snowflake,
        id: Snowflake,
        sent: u32,
        message: impl Into<Outgoing<'a>>,
    ) -> Result<Receipt, Error> {
        let message = message.into();
        if marker(message.body)? != sent {
            return Err(Error::ChangedMarker);
        }
        // A new webhook could not edit what the lost one posted.
        let hook = self
            .find_hook(self.channel_of(place)?)?
            .ok_or(Error::Http {
                status: 404,
                code: Some(UNKNOWN_WEBHOOK),
                detail: None,
            })?;
        let path = format!("/webhooks/{}/{}/messages/{id}", hook.id, hook.token);
        let result = self.edit_at(place, id, &path, &self.thread_query(place)?, message);
        self.forget_lost_hook(&hook, &result);
        result
    }

    /// Looks for the webhook again next time, because a person may have deleted it or moved it
    /// to another channel.
    fn forget_lost_hook<T>(&self, lost: &Hook, result: &Result<T, Error>) {
        if result.is_err() {
            self.hooks().retain(|_, hook| hook.id != lost.id);
        }
    }

    fn hooks(&self) -> MutexGuard<'_, HashMap<Snowflake, Hook>> {
        self.hooks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The webhook that posts in a place, as a message names its author.
    ///
    /// # Errors
    /// Discord refuses to list the webhooks, or a transport failure.
    pub fn hook_id(&self, place: Snowflake) -> Result<Option<Snowflake>, Error> {
        let hook = self.find_hook(self.channel_of(place)?)?;
        Ok(hook.map(|hook| hook.id))
    }

    fn thread_query(&self, place: Snowflake) -> Result<Vec<(&'static str, String)>, Error> {
        Ok(if self.channel_of(place)? == place {
            Vec::new()
        } else {
            vec![("thread_id", place.to_string())]
        })
    }

    fn hook(&self, channel: Snowflake) -> Result<Hook, Error> {
        if let Some(hook) = self.find_hook(channel)? {
            return Ok(hook);
        }
        let made: Listed = self.request(
            &Method::POST,
            &format!("/channels/{channel}/webhooks"),
            &[],
            Some(&json!({"name":NAME})),
        )?;
        let hook = Hook {
            id: made.id,
            token: made.token.ok_or(Error::InvalidResponse)?,
        };
        self.hooks().insert(channel, hook.clone());
        Ok(hook)
    }

    fn find_hook(&self, channel: Snowflake) -> Result<Option<Hook>, Error> {
        let known = self.hooks().get(&channel).cloned();
        if known.is_some() {
            return Ok(known);
        }
        let bot = self.bot_id()?;
        let listed: Vec<Listed> = self.get(&format!("/channels/{channel}/webhooks"))?;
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
            self.hooks().insert(channel, hook.clone());
        }
        Ok(own)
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
        let emojis = self.emojis(app.id)?;
        Ok(FACES
            .iter()
            .filter_map(|(name, _)| emojis.iter().find(|emoji| emoji.name == *name))
            .map(|emoji| emoji.id)
            .collect())
    }

    /// The avatars that the application does not have yet.
    pub(crate) fn missing_faces(
        &self,
        app: Snowflake,
    ) -> Result<Vec<(&'static str, &'static [u8])>, Error> {
        let emojis = self.emojis(app)?;
        Ok(FACES
            .into_iter()
            .filter(|(name, _)| emojis.iter().all(|emoji| emoji.name != *name))
            .collect())
    }

    fn emojis(&self, app: Snowflake) -> Result<Vec<Emoji>, Error> {
        let emojis: Emojis = self.get(&format!("/applications/{app}/emojis"))?;
        Ok(emojis.items)
    }

    /// Gives the home channel's webhook its avatar. Returns false when it has one.
    pub(crate) fn dress_hook(&self, avatar: &Value) -> Result<bool, Error> {
        let hook = self.hook(self.home_channel())?;
        let path = format!("/webhooks/{}/{}", hook.id, hook.token);
        let current: Dressed = self.get(&path)?;
        if current.avatar.is_some() {
            return Ok(false);
        }
        let _: Value = self.request(&Method::PATCH, &path, &[], Some(&json!({"avatar":avatar})))?;
        Ok(true)
    }
}
