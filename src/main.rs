use std::{net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use delire::{
    admin::{self, UserPatch},
    app::{AppState, Clock, router},
    auth::{self, Role},
    config::{Config, LogFormat},
    db,
    i18n::Lang,
    mcp, papers, sources, tokens,
};
use sqlx::SqlitePool;
use tracing_subscriber::{EnvFilter, fmt::writer::BoxMakeWriter};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// TOML configuration file.
    #[arg(long, global = true, env = "DELIRE_CONFIG")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the web server (runs migrations first).
    Serve,
    /// Serve MCP on stdin and stdout, as a client of a running instance.
    ///
    /// Acts as the user whose API token is in DELIRE_TOKEN.
    Mcp {
        /// The instance's URL.
        #[arg(long, default_value = "http://127.0.0.1:8080")]
        url: String,
    },
    /// Manage users from the shell, such as when no admin can log in.
    Admin {
        #[command(subcommand)]
        command: AdminCommand,
    },
    /// Manage a user's API tokens.
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// Write a copy of the database to a file, even while the server runs.
    ///
    /// The copy holds password hashes and secrets: only its owner can read it.
    Backup {
        file: PathBuf,
        /// Replace the file if it exists, once the new copy is complete.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum AdminCommand {
    /// Create a local user. The first one on an instance is an admin.
    CreateUser {
        email: String,
        /// Make them an admin.
        #[arg(long)]
        admin: bool,
        /// Generate a password and print it, shown this once; without it they have none.
        #[arg(long)]
        password: bool,
    },
    /// Give a user a new password, printed this once, and end their sessions.
    ResetPassword { email: String },
    /// Disable a user: their sessions and tokens stop at once.
    DisableUser { email: String },
}

#[derive(Subcommand)]
enum TokenCommand {
    /// Create a token and print its secret, shown this once.
    Create {
        /// The user's email.
        #[arg(long)]
        user: String,
        #[arg(long)]
        name: String,
        /// Days until it stops working; never if absent.
        #[arg(long)]
        expires_in_days: Option<u32>,
    },
    /// List the user's tokens that are not revoked.
    List {
        /// The user's email.
        #[arg(long)]
        user: String,
    },
    /// Revoke a token by id; it stops working at once.
    Revoke {
        /// The user's email.
        #[arg(long)]
        user: String,
        id: String,
    },
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let result = runtime.block_on(run());
    // Without waiting for a blocking call, such as a name lookup that gets no answer.
    runtime.shutdown_background();
    result
}

async fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(cli.config)?;
    // Elsewhere stdout carries the result: a secret, a list, or the protocol under `mcp`.
    let serving = matches!(cli.command, Command::Serve);
    init_logging(config.log_format, serving);

    match cli.command {
        Command::Serve => serve(config).await,
        Command::Mcp { url } => {
            let token =
                std::env::var("DELIRE_TOKEN").context("set DELIRE_TOKEN to an API token")?;
            mcp::stdio(&url, token).await
        }
        Command::Admin { command } => admin(config, command).await,
        Command::Token { command } => token(config, command).await,
        Command::Backup { file, force } => db::backup(&config.data_dir, &file, force).await,
    }
}

async fn user_id(db: &SqlitePool, email: &str) -> anyhow::Result<String> {
    sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
        .bind(email.trim().to_lowercase())
        .fetch_optional(db)
        .await?
        .with_context(|| format!("no user with the email {email}"))
}

/// A password for the user to change once logged in.
fn generated_password() -> String {
    let mut password = auth::random_token();
    password.truncate(24);
    password
}

async fn admin(config: Config, command: AdminCommand) -> anyhow::Result<()> {
    let db = db::open(&config.data_dir).await?;
    let now = Clock::default().now();
    match command {
        AdminCommand::CreateUser {
            email,
            admin,
            password,
        } => {
            let role = if admin { Role::Admin } else { Role::User };
            let password = password.then(generated_password);
            let created =
                admin::create_user(&db, &email, password.clone(), role, Lang::En, now).await?;
            if let Err((_, key)) = created {
                bail!(Lang::En.t(key));
            }
            if let Some(password) = password {
                println!("{password}");
            }
        }
        AdminCommand::ResetPassword { email } => {
            let id = user_id(&db, &email).await?;
            let password = generated_password();
            admin::reset_password(&db, &id, password.clone()).await?;
            println!("{password}");
        }
        AdminCommand::DisableUser { email } => {
            let id = user_id(&db, &email).await?;
            let patch = UserPatch {
                disabled: Some(true),
                ..UserPatch::default()
            };
            if let Err((_, key)) = admin::update_user(&db, &id, patch, now).await? {
                bail!(Lang::En.t(key));
            }
        }
    }
    db.close().await;
    Ok(())
}

async fn token(config: Config, command: TokenCommand) -> anyhow::Result<()> {
    let db = db::open(&config.data_dir).await?;
    let (TokenCommand::Create { user, .. }
    | TokenCommand::List { user }
    | TokenCommand::Revoke { user, .. }) = &command;
    let user = user.clone();
    let user_id = user_id(&db, &user).await?;
    let now = Clock::default().now();
    match command {
        TokenCommand::Create {
            name,
            expires_in_days,
            ..
        } => match tokens::create(&db, &user_id, &name, expires_in_days, now).await? {
            Ok(created) => println!("{}", created.secret),
            Err(key) => bail!(Lang::En.t(key)),
        },
        TokenCommand::List { .. } => {
            for t in tokens::list(&db, &user_id).await? {
                println!(
                    "{}\t{}\t{}…\tcreated {}\tlast used {}\texpires {}",
                    t.id,
                    t.name,
                    t.prefix,
                    t.created_at,
                    t.last_used_at.as_deref().unwrap_or("never"),
                    t.expires_at.as_deref().unwrap_or("never"),
                );
            }
        }
        TokenCommand::Revoke { id, .. } => {
            if !tokens::revoke(&db, &user_id, &id, now).await? {
                bail!("no live token {id} for {user}");
            }
        }
    }
    db.close().await;
    Ok(())
}

async fn serve(config: Config) -> anyhow::Result<()> {
    let (version, data_dir) = (env!("CARGO_PKG_VERSION"), config.data_dir.display());
    tracing::info!(version, %data_dir, "starting");
    let db = db::open(&config.data_dir).await?;
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
    tracing::info!(addr = %listener.local_addr()?, "listening");
    let state = AppState::new(db.clone(), config);
    tokio::spawn(auth::clean_sessions_daily(state.clone()));
    let checks = tokio::spawn(sources::check_hourly(state.clone()));
    let lookups = tokio::spawn(papers::keep_looking_up(state.clone(), papers::RETRY));
    let server = axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        shutdown().await;
        tracing::info!("shutting down");
    });
    tokio::select! {
        result = async { server.await } => result?,
        // A client that never finishes its request would hold the stop until Docker, after 10 s,
        // kills the process.
        () = async {
            shutdown().await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        } => tracing::warn!("requests still open after 5 s, stopping without them"),
    }
    // What they leave undone waits in the database for the next start.
    checks.abort();
    lookups.abort();
    db.close().await;
    Ok(())
}

/// `RUST_LOG` replaces the default levels. A command that ends says nothing unless something is
/// wrong: cron mails whatever is printed.
fn init_logging(format: LogFormat, serving: bool) {
    // The MCP library logs several lines a request at the info level.
    let default = if serving { "info,rmcp=warn" } else { "warn" };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| default.into());
    let writer = if serving {
        BoxMakeWriter::new(std::io::stdout)
    } else {
        BoxMakeWriter::new(std::io::stderr)
    };
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer);
    match format {
        LogFormat::Pretty => builder.init(),
        LogFormat::Json => builder.json().init(),
    }
}

async fn shutdown() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
