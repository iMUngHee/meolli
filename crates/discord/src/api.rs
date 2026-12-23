//! Any request of Discord's API that stays inside the served guild.
//!
//! Every ID that could name another place is looked up first, and what gives access to a
//! webhook never leaves this module.

#[cfg(test)]
mod tests;

use reqwest::{Method, Url};
use serde::Deserialize;
use serde_json::Value;

use crate::{DiscordClient, Error, Snowflake, uncertain};

const OUTSIDE: Error = Error::Setup(
    "only paths below /guilds/<this server>, /channels, /webhooks/<id> and /stage-instances \
     are open, for things in this server",
);

#[derive(Deserialize)]
struct Located {
    guild_id: Option<Snowflake>,
}

impl DiscordClient {
    /// Makes one request on the served guild, its channels, their messages and webhooks.
    ///
    /// The path starts after the API version, with or without a slash, and may carry a query.
    ///
    /// # Errors
    /// A guild that is not served as a whole, a path or body that reaches outside it, a Discord
    /// rejection or a transport failure.
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Error> {
        if !self.whole_server() {
            return Err(Error::Setup(
                "this needs a server opened with `meolli discord setup --whole-server`",
            ));
        }
        let method = match method.to_ascii_uppercase().as_str() {
            "GET" => Method::GET,
            "POST" => Method::POST,
            "PUT" => Method::PUT,
            "PATCH" => Method::PATCH,
            "DELETE" => Method::DELETE,
            _ => return Err(Error::Setup("use GET, POST, PUT, PATCH or DELETE")),
        };
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let parts = segments(path).ok_or(OUTSIDE)?;
        self.verify_path(&method, &parts)?;
        if let Some(body) = body {
            self.verify_references(body)?;
        }
        let query = Url::parse(&format!("{}/?{query}", self.endpoint))
            .map_err(|_source| OUTSIDE)?
            .query_pairs()
            .into_owned()
            .collect::<Vec<_>>();
        let query: Vec<_> = query
            .iter()
            .map(|(name, value)| (name.as_str(), value.clone()))
            .collect();
        let path = format!("/{}", parts.join("/"));
        let answer: Result<Value, Error> = self.request(&method, &path, &query, body);
        let mut answer = if method == Method::GET {
            answer?
        } else {
            answer.map_err(uncertain)?
        };
        hide_tokens(&mut answer);
        Ok(answer)
    }

    fn verify_path(&self, method: &Method, parts: &[&str]) -> Result<(), Error> {
        let id = |text: &str| text.parse::<Snowflake>().map_err(|_source| OUTSIDE);
        match parts {
            ["channels", _, "followers"] | ["channels", _, "messages", _, "crosspost"] => {
                Err(Error::Setup("this would publish outside this server"))
            }
            ["channels", channel]
                if *method == Method::DELETE && id(channel)? == self.home_channel() =>
            {
                Err(Error::Setup("meolli needs its home channel"))
            }
            ["guilds", guild, ..] if id(guild)? == self.guild() => Ok(()),
            ["channels", channel, ..] | ["stage-instances", channel] => {
                self.verify_inside(id(channel)?)
            }
            // The body names the channel.
            ["stage-instances"] => Ok(()),
            // A longer path carries the webhook's token.
            ["webhooks", webhook] => {
                let webhook: Located = self.get(&format!("/webhooks/{}", id(webhook)?))?;
                if webhook.guild_id == Some(self.guild()) {
                    Ok(())
                } else {
                    Err(OUTSIDE)
                }
            }
            _ => Err(OUTSIDE),
        }
    }

    fn verify_inside(&self, channel: Snowflake) -> Result<(), Error> {
        if self.is_known_in_guild(channel) {
            return Ok(());
        }
        let found: Located = self.get(&format!("/channels/{channel}"))?;
        if found.guild_id == Some(self.guild()) {
            Ok(())
        } else {
            Err(Error::Privacy("the channel is not in this server"))
        }
    }

    /// Checks the guilds and channels a body refers to, however deep.
    fn verify_references(&self, body: &Value) -> Result<(), Error> {
        match body {
            Value::Array(items) => items
                .iter()
                .try_for_each(|item| self.verify_references(item)),
            Value::Object(fields) => fields.iter().try_for_each(|(name, value)| {
                let guilds = name.ends_with("guild_id") || name.ends_with("guild_ids");
                let channels = name.ends_with("channel_id")
                    || name.ends_with("channel_ids")
                    || name == "parent_id";
                if !guilds && !channels {
                    return self.verify_references(value);
                }
                for id in ids(value)? {
                    if channels {
                        self.verify_inside(id)?;
                    } else if id != self.guild() {
                        return Err(Error::Privacy("the body names another server"));
                    }
                }
                Ok(())
            }),
            _ => Ok(()),
        }
    }
}

/// The IDs in a field that holds one, several or none.
fn ids(value: &Value) -> Result<Vec<Snowflake>, Error> {
    let one = |value: &Value| match value {
        Value::String(text) => text.parse(),
        Value::Number(number) => number.to_string().parse(),
        _ => Err(Error::InvalidId),
    };
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => items.iter().map(one).collect(),
        value => Ok(vec![one(value)?]),
    }
}

/// The parts of a path, or None when it could mean another path than it says. Only characters
/// beyond ASCII may be escaped, such as emoji. The first slash is optional, because Git Bash
/// turns an argument that starts with one into a Windows path.
fn segments(path: &str) -> Option<Vec<&str>> {
    let hides_ascii = |part: &str| {
        part.split('%').skip(1).any(|escape| {
            !escape.starts_with(|c: char| matches!(c, '8'..='9' | 'a'..='f' | 'A'..='F'))
        })
    };
    let plain = |part: &&str| {
        !part.is_empty()
            && !part.starts_with('.')
            && !hides_ascii(part)
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"@%:._~-".contains(&c))
    };
    let parts: Vec<_> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
    parts.iter().all(plain).then_some(parts)
}

/// Removes the tokens with which anyone could post, and the addresses that contain them.
fn hide_tokens(answer: &mut Value) {
    match answer {
        Value::Array(items) => items.iter_mut().for_each(hide_tokens),
        Value::Object(fields) => {
            if fields.remove("token").is_some() {
                fields.remove("url");
            }
            fields.values_mut().for_each(hide_tokens);
        }
        _ => {}
    }
}
