use std::{net::SocketAddr, path::PathBuf};

use anyhow::{Context, ensure};
use figment::{
    Figment,
    providers::{Env, Format, Serialized, Toml},
};
use openidconnect::ClientSecret;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub listen: SocketAddr,
    pub data_dir: PathBuf,
    /// Public URL the instance is reached at; enables HSTS when it is https.
    pub public_url: Option<String>,
    pub log_format: LogFormat,
    /// How long a login lasts, in days, unless the instance settings say otherwise.
    pub session_days: u32,
    /// Take the client IP from the last `X-Forwarded-For` entry (behind a reverse proxy).
    pub trust_proxy: bool,
    pub auth: AuthConfig,
}

/// How users log in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfig {
    /// Local accounts, with an email and a password.
    pub local: bool,
    pub oidc: Option<OidcConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OidcConfig {
    /// Exactly as the provider spells it, trailing slash included.
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<ClientSecret>,
    /// A file holding the client secret, instead of `client_secret`.
    pub client_secret_file: Option<PathBuf>,
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
    /// Only members of one of these groups can log in; everyone if empty.
    #[serde(default)]
    pub allowed_groups: Vec<String>,
    /// If set, members of one of these groups are admins and the others are not.
    #[serde(default)]
    pub admin_groups: Vec<String>,
    /// Whether a first login creates the account.
    #[serde(default = "default_true")]
    pub auto_create_users: bool,
}

fn default_scopes() -> Vec<String> {
    ["openid", "profile", "email", "groups"]
        .map(String::from)
        .to_vec()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Pretty,
    Json,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: ([127, 0, 0, 1], 8080).into(),
            data_dir: "data".into(),
            public_url: None,
            log_format: LogFormat::Pretty,
            session_days: 30,
            trust_proxy: false,
            auth: AuthConfig {
                local: true,
                oidc: None,
            },
        }
    }
}

impl Config {
    /// Defaults, then the optional TOML file, then `DELIRE_*` env vars (nested keys split on `__`).
    pub fn load(file: Option<PathBuf>) -> anyhow::Result<Self> {
        let mut figment = Figment::from(Serialized::defaults(Config::default()));
        if let Some(file) = file {
            figment = figment.merge(Toml::file_exact(file));
        }
        figment
            .merge(Env::prefixed("DELIRE_").ignore(&["config"]).split("__"))
            .extract::<Self>()?
            .checked()
    }

    /// Reads the client secret's file and refuses login settings that cannot work.
    fn checked(mut self) -> anyhow::Result<Self> {
        let Some(oidc) = &mut self.auth.oidc else {
            ensure!(
                self.auth.local,
                "auth.local is off and auth.oidc is not set"
            );
            return Ok(self);
        };
        ensure!(self.public_url.is_some(), "auth.oidc needs public_url");
        if let Some(file) = &oidc.client_secret_file {
            ensure!(
                oidc.client_secret.is_none(),
                "set auth.oidc.client_secret or client_secret_file, not both"
            );
            let secret = std::fs::read_to_string(file)
                .with_context(|| format!("reading {}", file.display()))?;
            oidc.client_secret = Some(ClientSecret::new(secret.trim().to_owned()));
        }
        ensure!(
            oidc.client_secret
                .as_ref()
                .is_some_and(|s| !s.secret().is_empty()),
            "auth.oidc needs client_secret or client_secret_file"
        );
        Ok(self)
    }

    pub fn https(&self) -> bool {
        self.public_url
            .as_deref()
            .is_some_and(|u| u.starts_with("https://"))
    }

    /// Cookies are `Secure` unless the instance is explicitly served over plain http.
    pub fn cookie_secure(&self) -> bool {
        !self
            .public_url
            .as_deref()
            .is_some_and(|u| u.starts_with("http://"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(toml: &str) -> anyhow::Result<Config> {
        Figment::from(Serialized::defaults(Config::default()))
            .merge(Toml::string(toml))
            .extract::<Config>()?
            .checked()
    }

    #[test]
    fn oidc_settings() {
        const OIDC: &str = "[auth.oidc]\nissuer = \"https://id.example.com\"\nclient_id = \"d\"\n";
        const URL: &str = "public_url = \"https://read.example.com\"\n";
        assert!(load("").unwrap().auth.oidc.is_none());
        assert!(load("[auth]\nlocal = false").is_err());
        assert!(load(&format!("{URL}{OIDC}")).is_err(), "no secret");
        let secret = "client_secret = \"s3cret\"\n";
        assert!(load(&format!("{OIDC}{secret}")).is_err(), "no public_url");

        let config = load(&format!("{URL}{OIDC}{secret}")).unwrap();
        assert!(!format!("{config:?}").contains("s3cret"));
        let oidc = config.auth.oidc.unwrap();
        assert!(oidc.auto_create_users && oidc.allowed_groups.is_empty());
        assert_eq!(oidc.scopes, ["openid", "profile", "email", "groups"]);

        let file = std::env::temp_dir().join(format!("delire-secret-{}", std::process::id()));
        std::fs::write(&file, "from file\n").unwrap();
        let from_file = format!("{URL}{OIDC}client_secret_file = {file:?}\n");
        let both = load(&format!("{from_file}{secret}"));
        let oidc = load(&from_file).unwrap().auth.oidc.unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(oidc.client_secret.unwrap().secret(), "from file");
        assert!(both.is_err());
    }
}
