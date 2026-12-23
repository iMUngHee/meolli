//! Discovers the application and provisions a channel with private overwrites.

#[cfg(test)]
mod tests;

use std::num::NonZeroU64;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Channel, DiscordClient, Error, Guild, Permissions, Snowflake, Target, VIEW_CHANNEL};

const ADD_REACTIONS: u64 = 1 << 6;
const MANAGE_CHANNELS: u64 = 1 << 4;
const SEND_MESSAGES: u64 = 1 << 11;
const MANAGE_MESSAGES: u64 = 1 << 13;
const READ_MESSAGE_HISTORY: u64 = 1 << 16;
const MANAGE_ROLES: u64 = 1 << 28;
const MANAGE_THREADS: u64 = 1 << 34;
const CREATE_PUBLIC_THREADS: u64 = 1 << 35;
const SEND_MESSAGES_IN_THREADS: u64 = 1 << 38;
/// Application flags. The limited one is for bots in fewer than 100 servers.
const MESSAGE_CONTENT: u64 = 1 << 18;
const MESSAGE_CONTENT_LIMITED: u64 = 1 << 19;
const USE_CHANNEL: u64 = VIEW_CHANNEL
    | SEND_MESSAGES
    | MANAGE_MESSAGES
    | READ_MESSAGE_HISTORY
    | ADD_REACTIONS
    | MANAGE_THREADS
    | CREATE_PUBLIC_THREADS
    | SEND_MESSAGES_IN_THREADS;
/// Stands for the server until setup has found it. Discord assigns no such ID.
const UNKNOWN: Snowflake = Snowflake(NonZeroU64::MIN);
const PROVISION: u64 = USE_CHANNEL | MANAGE_CHANNELS | MANAGE_ROLES;
const MEMBER: u64 =
    VIEW_CHANNEL | SEND_MESSAGES | SEND_MESSAGES_IN_THREADS | READ_MESSAGE_HISTORY | ADD_REACTIONS;

#[derive(Debug, Default, Clone)]
pub struct SetupTarget {
    /// Found by setup when the bot is in one server only.
    pub guild: Option<Snowflake>,
    pub default_agent: Option<String>,
    pub allowed_users: Vec<Snowflake>,
}

#[derive(Debug)]
pub enum Setup {
    Invite { url: String, reason: Option<String> },
    Ready(Target),
    Create(Box<Provision>),
}

#[derive(Debug)]
pub struct Provision {
    discord: DiscordClient,
    app: Snowflake,
    bot: Snowflake,
    topic: String,
}

#[derive(Deserialize)]
struct Application {
    id: Snowflake,
    flags: u64,
}

#[derive(Deserialize)]
struct Membership {
    id: Snowflake,
    name: String,
}

#[derive(Deserialize)]
struct EffectivePermissions {
    permissions: Permissions,
}

#[derive(Deserialize)]
struct GuildChannel {
    id: Snowflake,
    topic: Option<String>,
}

impl Target {
    #[must_use]
    pub const fn channel_id(&self) -> Snowflake {
        self.channel
    }

    /// The channel's address in the Discord app.
    #[must_use]
    pub fn link(&self) -> String {
        format!(
            "https://discord.com/channels/{}/{}",
            self.guild, self.channel
        )
    }

    #[must_use]
    pub fn default_agent(&self) -> Option<&str> {
        self.default_agent.as_deref()
    }
}

impl Setup {
    /// Inspects the requested bot and existing channel.
    ///
    /// The only change it makes in Discord is to turn on a missing Message Content Intent.
    ///
    /// # Errors
    /// Invalid configuration, unsafe Discord permissions, or an API failure.
    pub fn inspect(
        token: &str,
        saved: Option<Target>,
        requested: SetupTarget,
    ) -> Result<Self, Error> {
        let (target, existing) = setup_target(saved, requested)?;
        DiscordClient::new(target, token)?.inspect_setup(existing)
    }
}

fn setup_target(saved: Option<Target>, requested: SetupTarget) -> Result<(Target, bool), Error> {
    let Some(mut target) = saved else {
        let guild = requested.guild.unwrap_or(UNKNOWN);
        return Ok((
            Target {
                guild,
                channel: guild,
                allowed_users: requested.allowed_users,
                default_agent: requested.default_agent,
                allowed_agents: Vec::new(),
            },
            false,
        ));
    };
    if requested.guild.is_some_and(|guild| guild != target.guild)
        || requested
            .allowed_users
            .iter()
            .any(|id| !target.allowed_users.contains(id))
        || requested.default_agent.as_ref().is_some_and(|alias| {
            target
                .default_agent
                .as_ref()
                .is_some_and(|old| old != alias)
        })
    {
        return Err(Error::Setup(
            "setup options conflict with the existing configuration",
        ));
    }
    if target.default_agent.is_none() {
        target.default_agent = requested.default_agent;
    }
    Ok((target, true))
}

impl DiscordClient {
    fn inspect_setup(mut self, existing: bool) -> Result<Setup, Error> {
        let app: Application = self.get("/applications/@me")?;
        let bot = self.bot_id()?;
        if self.target.default_agent.is_none() {
            return Err(Error::Setup(
                "pass --agent with the pager alias to receive Discord mail",
            ));
        }
        if self.target.guild == UNKNOWN {
            let Some(guild) = self.only_guild()? else {
                return Ok(invite(app.id, None, None));
            };
            self.target.guild = guild;
            self.target.channel = guild;
        }
        let id = self.target.guild;
        let guild: Guild = match self.get(&format!("/guilds/{id}")) {
            Ok(guild) => guild,
            Err(
                Error::Http {
                    status: 403,
                    code: Some(50_001),
                }
                | Error::Http {
                    status: 404,
                    code: Some(10_004),
                },
            ) => return Ok(invite(app.id, Some(id), None)),
            Err(error) => return Err(error),
        };
        if guild.id != id {
            return Err(Error::InvalidResponse);
        }
        self.enable_message_content(&app)?;
        if !existing {
            self.target.allowed_users.sort_unstable();
            self.target.allowed_users.dedup();
            self.target
                .allowed_users
                .retain(|member| *member != guild.owner_id);
            self.target.allowed_users.insert(0, guild.owner_id);
        }
        self.verify_trusted_guild(&guild)?;
        if existing {
            if let Err(error) = self.verify_setup_channel(bot) {
                if matches!(error, Error::SetupPermissions(_))
                    && self.setup_guild_permissions(bot)? & USE_CHANNEL != USE_CHANNEL
                {
                    return Ok(invite(app.id, Some(id), Some(error.to_string())));
                }
                return Err(error);
            }
            return Ok(Setup::Ready(self.target));
        }
        let profile = Provision {
            discord: self,
            app: app.id,
            bot,
            topic: format!("Managed by meolli for bot {bot}"),
        };
        let mut profile = profile;
        if let Some(channel) = profile.find_channel()? {
            return Ok(Setup::Ready(profile.verify_channel(channel)?));
        }
        if profile.discord.setup_guild_permissions(bot)? & PROVISION != PROVISION {
            return Ok(invite(
                app.id,
                Some(id),
                Some("The bot needs additional setup permissions in this server.".into()),
            ));
        }
        Ok(Setup::Create(Box::new(profile)))
    }

    /// The bot's server, or None when it has none yet.
    fn only_guild(&self) -> Result<Option<Snowflake>, Error> {
        let guilds: Vec<Membership> = self.get("/users/@me/guilds")?;
        match guilds.as_slice() {
            [] => Ok(None),
            [guild] => Ok(Some(guild.id)),
            guilds => {
                let names: Vec<_> = guilds
                    .iter()
                    .map(|guild| format!("{} {:?}", guild.id, guild.name))
                    .collect();
                Err(Error::SeveralGuilds(names.join(", ")))
            }
        }
    }

    fn enable_message_content(&self, app: &Application) -> Result<(), Error> {
        const ALLOWED: u64 = MESSAGE_CONTENT | MESSAGE_CONTENT_LIMITED;
        if app.flags & ALLOWED != 0 {
            return Ok(());
        }
        let changed: Result<Application, Error> = self.request(
            &Method::PATCH,
            "/applications/@me",
            &[],
            Some(&json!({"flags": app.flags | MESSAGE_CONTENT_LIMITED})),
        );
        match changed {
            Ok(app) if app.flags & ALLOWED != 0 => Ok(()),
            Err(error) if !error.is_refusal() => Err(error),
            _ => Err(Error::Setup(
                "enable Message Content Intent on the application's Bot page",
            )),
        }
    }

    fn setup_guild_permissions(&self, bot: Snowflake) -> Result<u64, Error> {
        let id = self.target.guild;
        let effective: EffectivePermissions =
            self.get(&format!("/guilds/{id}/permissions/member/{bot}"))?;
        Ok(effective.permissions.0)
    }

    fn verify_setup_channel(&self, bot: Snowflake) -> Result<(), Error> {
        self.verify_private()?;
        let channel = self.target.channel;
        let effective: EffectivePermissions =
            self.get(&format!("/channels/{channel}/permissions/member/{bot}"))?;
        if effective.permissions.0 & USE_CHANNEL != USE_CHANNEL {
            let names = [
                (VIEW_CHANNEL, "VIEW_CHANNEL"),
                (SEND_MESSAGES, "SEND_MESSAGES"),
                (SEND_MESSAGES_IN_THREADS, "SEND_MESSAGES_IN_THREADS"),
                (READ_MESSAGE_HISTORY, "READ_MESSAGE_HISTORY"),
                (ADD_REACTIONS, "ADD_REACTIONS"),
                (MANAGE_MESSAGES, "MANAGE_MESSAGES"),
                (MANAGE_THREADS, "MANAGE_THREADS"),
                (CREATE_PUBLIC_THREADS, "CREATE_PUBLIC_THREADS"),
            ]
            .into_iter()
            .filter_map(|(bit, name)| (effective.permissions.0 & bit == 0).then_some(name))
            .collect::<Vec<_>>()
            .join(", ");
            return Err(Error::SetupPermissions(names));
        }
        Ok(())
    }
}

impl Provision {
    /// Encodes the identity that must be journaled before submitting the create.
    ///
    /// # Errors
    /// The target cannot be encoded.
    pub fn intent(&self) -> Result<Value, serde_json::Error> {
        #[derive(Serialize)]
        struct Intent<'a> {
            application: Snowflake,
            target: &'a Target,
        }
        serde_json::to_value(Intent {
            application: self.app,
            target: &self.discord.target,
        })
    }

    /// Creates the channel with all mandatory access rules in the original POST.
    ///
    /// # Errors
    /// Discord refuses the request, the result is uncertain, or privacy cannot be verified.
    pub fn create(mut self) -> Result<Target, Error> {
        let guild = self.discord.target.guild;
        let request = self.channel_request();
        let channel: Channel = match self.discord.request(
            &Method::POST,
            &format!("/guilds/{guild}/channels"),
            &[],
            Some(&request),
        ) {
            Ok(channel) => channel,
            Err(
                Error::Transport
                | Error::InvalidResponse
                | Error::Http {
                    status: 500..=599, ..
                },
            ) => {
                let channel = self.find_channel()?.ok_or(Error::UncertainCreate)?;
                return self.verify_channel(channel);
            }
            Err(error) => return Err(error),
        };
        self.verify_channel(channel.id)
    }

    fn channel_request(&self) -> Value {
        let mut overwrites = vec![
            overwrite(self.discord.target.guild, 0, 0, VIEW_CHANNEL),
            overwrite(self.bot, 1, USE_CHANNEL, 0),
        ];
        overwrites.extend(
            self.discord
                .target
                .allowed_users
                .iter()
                .copied()
                .filter(|user| *user != self.bot)
                .map(|user| overwrite(user, 1, MEMBER, 0)),
        );
        json!({
            "name":"meolli", "type":0, "topic":self.topic,
            "permission_overwrites":overwrites,
        })
    }

    fn verify_channel(&mut self, channel: Snowflake) -> Result<Target, Error> {
        self.discord.target.channel = channel;
        self.discord.verify_setup_channel(self.bot)?;
        let target = &self.discord.target;
        Ok(Target {
            guild: target.guild,
            channel,
            allowed_users: target.allowed_users.clone(),
            default_agent: target.default_agent.clone(),
            allowed_agents: target.allowed_agents.clone(),
        })
    }

    fn find_channel(&self) -> Result<Option<Snowflake>, Error> {
        let guild = self.discord.target.guild;
        let channels: Vec<GuildChannel> = self.discord.get(&format!("/guilds/{guild}/channels"))?;
        let mut found = channels
            .iter()
            .filter(|channel| channel.topic.as_deref() == Some(&self.topic));
        let first = found.next().map(|channel| channel.id);
        if found.next().is_some() {
            return Err(Error::Setup(
                "multiple channels match this meolli installation",
            ));
        }
        Ok(first)
    }
}

fn overwrite(id: Snowflake, kind: u8, allow: u64, deny: u64) -> Value {
    json!({"id":id,"type":kind,"allow":allow.to_string(),"deny":deny.to_string()})
}

/// Without a server, the person picks one while approving.
fn invite(app: Snowflake, guild: Option<Snowflake>, reason: Option<String>) -> Setup {
    let choice = guild.map_or_else(String::new, |guild| {
        format!("&guild_id={guild}&disable_guild_select=true")
    });
    Setup::Invite {
        url: format!(
            "https://discord.com/oauth2/authorize?client_id={app}{choice}&scope=bot&permissions={PROVISION}"
        ),
        reason,
    }
}
