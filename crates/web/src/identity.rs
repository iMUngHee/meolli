//! The key pair by which the Worker knows this computer.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signer as _, SigningKey};

use crate::{LinkError, Randomness};

/// The private half stays on this computer; the Worker is given [`Identity::public`].
pub struct Identity(SigningKey);

/// The private half as text, for the file it is kept in.
pub struct IdentityText(String);

impl IdentityText {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for IdentityText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IdentityText")
    }
}

impl Identity {
    /// Makes a new key pair.
    ///
    /// # Errors
    ///
    /// The system has no randomness.
    pub fn generate() -> Result<Self, Randomness> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_error| Randomness)?;
        Ok(Self(SigningKey::from_bytes(&bytes)))
    }

    /// Reads what [`Identity::to_text`] wrote.
    ///
    /// # Errors
    ///
    /// The text is not a private key.
    pub fn from_text(text: &str) -> Result<Self, LinkError> {
        let bytes = URL_SAFE_NO_PAD
            .decode(text.trim())
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or(LinkError::InvalidIdentity)?;
        Ok(Self(SigningKey::from_bytes(&bytes)))
    }

    #[must_use]
    pub fn to_text(&self) -> IdentityText {
        IdentityText(URL_SAFE_NO_PAD.encode(self.0.to_bytes()))
    }

    /// The public half, as the Worker's configuration takes it.
    #[must_use]
    pub fn public(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0.verifying_key().to_bytes())
    }

    /// Signs a challenge for one host, or nothing when it is not 32 bytes: the Worker must not
    /// be able to have a text of its choice signed.
    pub(crate) fn prove(&self, host: &str, challenge: &str) -> Option<String> {
        let bytes = URL_SAFE_NO_PAD.decode(challenge).ok()?;
        if bytes.len() != 32 {
            return None;
        }
        let text = format!("meolli web link 1\n{host}\n{challenge}");
        Some(URL_SAFE_NO_PAD.encode(self.0.sign(text.as_bytes()).to_bytes()))
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("public", &self.public())
            .finish_non_exhaustive()
    }
}
