//! Gives the served channel, the bot and, if it is meolli's own, the server their look.
//!
//! Every step looks first and changes only what is missing, so a person's own choice stays and
//! a second run changes nothing.

#[cfg(test)]
mod tests;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::webhook::Application;
use crate::{DiscordClient, Error, IncomingMessage};

const NAME: &str = "meolli";
const CHANNEL: &str = "talk";
pub(crate) const TOPIC: &str = "Talking with agents from afar.";
/// The start of the topic on channels from earlier setups, which ends with the bot's ID.
pub(crate) const OLD_TOPIC: &str = "Managed by meolli for bot ";
const ICON: &[u8] = include_bytes!("../assets/icon.png");
const BANNER: &[u8] = include_bytes!("../assets/banner.png");
/// The guide's first component ID. Counted send markers do not get this far.
const GUIDE: u32 = 2_147_483_647;
/// Repeating an interrupted post soon after shows no second guide.
const GUIDE_NONCE: &str = "meolliguide";
const ACCENT: u32 = 0x4f_7f_78;

/// What a step of [`DiscordClient::furnish`] came to.
#[derive(Debug)]
pub struct Furnished {
    pub what: &'static str,
    /// Whether something changed.
    pub result: Result<bool, Error>,
}

#[derive(Deserialize)]
struct Server {
    name: String,
    icon: Option<String>,
}

#[derive(Deserialize)]
struct Profile {
    avatar: Option<String>,
    banner: Option<String>,
}

#[derive(Deserialize)]
struct Card {
    icon: Option<String>,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
struct Described {
    name: String,
    topic: Option<String>,
}

#[derive(Deserialize)]
struct Pins {
    items: Vec<Pin>,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
struct Pin {
    pinned_at: String,
    message: IncomingMessage,
}

impl DiscordClient {
    /// Completes the look of the channel and the bot, and of the server if it is meolli's own.
    /// A step that fails leaves the others to go on, because messages arrive without it.
    #[must_use]
    pub fn furnish(&self, own_server: bool) -> Vec<Furnished> {
        type Step = fn(&DiscordClient) -> Result<bool, Error>;
        let steps: [(&'static str, Step); 6] = [
            ("the bot's profile", Self::furnish_bot),
            ("the application's card", Self::furnish_application),
            ("the channel's topic", Self::furnish_channel),
            ("the pinned guide", Self::furnish_guide),
            ("the sessions' avatars", Self::furnish_faces),
            ("the sessions' webhook", Self::furnish_hook),
        ];
        let server: Option<(&'static str, Step)> =
            own_server.then_some(("the server's name and icon", Self::furnish_server));
        server
            .into_iter()
            .chain(steps)
            .map(|(what, step)| Furnished {
                what,
                result: step(self),
            })
            .collect()
    }

    /// Changes the given fields. Returns whether there were any.
    fn change(&self, path: &str, fields: &Value) -> Result<bool, Error> {
        if fields.as_object().is_none_or(serde_json::Map::is_empty) {
            return Ok(false);
        }
        let _: Value = self.request(&Method::PATCH, path, &[], Some(fields))?;
        Ok(true)
    }

    fn furnish_server(&self) -> Result<bool, Error> {
        let path = format!("/guilds/{}", self.guild());
        let server: Server = self.get(&path)?;
        let mut fields = json!({});
        if server.name != NAME {
            fields["name"] = json!(NAME);
        }
        if server.icon.is_none() {
            fields["icon"] = image(ICON);
        }
        self.change(&path, &fields)
    }

    fn furnish_bot(&self) -> Result<bool, Error> {
        let profile: Profile = self.get("/users/@me")?;
        let mut fields = json!({});
        if profile.avatar.is_none() {
            fields["avatar"] = image(ICON);
        }
        if profile.banner.is_none() {
            fields["banner"] = image(BANNER);
        }
        self.change("/users/@me", &fields)
    }

    fn furnish_application(&self) -> Result<bool, Error> {
        let card: Card = self.get("/applications/@me")?;
        let mut fields = json!({});
        if card.icon.is_none() {
            fields["icon"] = image(ICON);
        }
        if card.description.is_empty() {
            fields["description"] = json!(TOPIC);
        }
        self.change("/applications/@me", &fields)
    }

    /// Leaves a topic that a person wrote.
    fn furnish_channel(&self) -> Result<bool, Error> {
        let path = format!("/channels/{}", self.home_channel());
        let channel: Described = self.get(&path)?;
        let old_topic = format!("{OLD_TOPIC}{}", self.bot_id()?);
        let plain = |topic: &str| topic.is_empty() || topic == old_topic;
        if !channel.topic.as_deref().is_none_or(plain) {
            return Ok(false);
        }
        let mut fields = json!({"topic":TOPIC});
        if channel.name == NAME {
            fields["name"] = json!(CHANNEL);
        }
        self.change(&path, &fields)
    }

    /// Completes a guide that an interrupted run left without its pin.
    fn furnish_guide(&self) -> Result<bool, Error> {
        let home = self.home_channel();
        let body = guide(self.whole_server());
        let pinned = self.pinned_guide()?;
        let is_pinned = pinned.is_some();
        let known = match pinned {
            None => self.find_guide(self.history(home, None)?)?,
            pinned => pinned,
        };
        let id = match known {
            Some(guide) if words(&guide.components) == words(&body["components"]) => {
                if is_pinned {
                    return Ok(false);
                }
                guide.id
            }
            Some(guide) => self.edit_in(home, guide.id, GUIDE, &body)?.id,
            None => self.post_in(home, &body, GUIDE_NONCE)?.id,
        };
        if !is_pinned {
            let pin = format!("/channels/{home}/messages/pins/{id}");
            let _: Value = self.request(&Method::PUT, &pin, &[], None)?;
        }
        Ok(true)
    }

    fn pinned_guide(&self) -> Result<Option<IncomingMessage>, Error> {
        let path = format!("/channels/{}/messages/pins", self.home_channel());
        let mut query = Vec::new();
        loop {
            let pins: Pins = self.request(&Method::GET, &path, &query, None)?;
            let oldest = pins.items.last().map(|pin| pin.pinned_at.clone());
            let messages = pins.items.into_iter().map(|pin| pin.message);
            let found = self.find_guide(messages)?;
            match oldest {
                Some(oldest) if found.is_none() && pins.has_more => {
                    query = vec![("before", oldest)];
                }
                _ => return Ok(found),
            }
        }
    }

    fn find_guide(
        &self,
        messages: impl IntoIterator<Item = IncomingMessage>,
    ) -> Result<Option<IncomingMessage>, Error> {
        let bot = self.bot_id()?;
        Ok(messages.into_iter().find(|message| {
            let first = message.components.first();
            message.author.id == bot && first.is_some_and(|first| first["id"] == GUIDE)
        }))
    }

    fn furnish_faces(&self) -> Result<bool, Error> {
        let app: Application = self.get("/applications/@me")?;
        let missing = self.missing_faces(app.id)?;
        for (name, face) in &missing {
            let _: Value = self.request(
                &Method::POST,
                &format!("/applications/{}/emojis", app.id),
                &[],
                Some(&json!({"name":name,"image":image(face)})),
            )?;
        }
        Ok(!missing.is_empty())
    }

    fn furnish_hook(&self) -> Result<bool, Error> {
        self.dress_hook(&image(ICON))
    }
}

/// The name and topic with which setup creates the channel.
pub(crate) fn channel_look() -> Value {
    json!({"name":CHANNEL,"type":0,"topic":TOPIC})
}

fn guide(whole_server: bool) -> Value {
    let first = if whole_server {
        "**Or write first**, here or in any other channel of this server. A session answers in \
         a new thread: the one the channel is named after, or else the one that was active \
         last. Begin with a session's name, as in `name: how is it going?`, to choose another. \
         Ask any session to make a channel for a project."
    } else {
        "**Or write here first.** The session that was active last answers in a new thread. \
         Begin with a session's name, as in `name: how is it going?`, to choose another."
    };
    let text = |content: &str| json!({"type":10,"content":content});
    json!({"flags":32768,"components":[
        {"type":17,"id":GUIDE,"accent_color":ACCENT,"components":[
            text("## Talking with agents from afar"),
            text("**Leaving your desk?** Tell a session in its terminal, for example \
                  “I am going, let's talk on Discord.” It opens a thread here and mentions you. \
                  Each session gets its own thread, so you can talk with several at once."),
            text("**Back again?** Go on in the terminal. The thread stays open, and you can \
                  write in either. When you are done with it, tell the session to close it."),
            text(first),
            {"type":14},
            text("-# Under your messages: 📨 handed to the session · ✅ it wrote back · \
                  ⏳ no answer for 10 minutes · ❌ not delivered, with the reason below it"),
        ]}
    ]})
}

/// Every text in a component tree. Discord returns components with fields it added.
fn words(components: &(impl serde::Serialize + ?Sized)) -> Vec<String> {
    fn collect(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| collect(item, found)),
            Value::Object(fields) => {
                if let Some(Value::String(text)) = fields.get("content") {
                    found.push(text.clone());
                }
                if let Some(inner) = fields.get("components") {
                    collect(inner, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    collect(&json!(components), &mut found);
    found
}

fn image(png: &[u8]) -> Value {
    json!(format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(png)
    ))
}
