use crate::tunnel::{self, SshTunnelConfig, SshTunnelGuard};
use anyhow::{bail, Result};
use clap::{
    crate_authors, crate_description, crate_version, value_parser, Arg, ArgAction, ArgMatches,
    Command,
};
use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseOptions {
    pub database_url: String,
    pub database_token: Option<String>,
    pub wait_timeout: usize,
    pub tunnel: Option<SshTunnelConfig>,
}

pub struct ResolvedDatabaseConnection {
    pub database_url: String,
    pub database_token: Option<String>,
    _tunnel: Option<SshTunnelGuard>,
}

impl DatabaseOptions {
    pub async fn resolve(self) -> Result<ResolvedDatabaseConnection> {
        match self.tunnel {
            Some(tunnel_config) => {
                let tunnel = tunnel::establish_tunnel(
                    self.database_url.clone(),
                    tunnel_config,
                    self.wait_timeout,
                )
                .await?;

                Ok(ResolvedDatabaseConnection {
                    database_url: tunnel.database_url,
                    database_token: self.database_token,
                    _tunnel: Some(tunnel.guard),
                })
            }
            None => Ok(ResolvedDatabaseConnection {
                database_url: self.database_url,
                database_token: self.database_token,
                _tunnel: None,
            }),
        }
    }
}

pub fn cli_command() -> Command {
    Command::new("geni")
        .about(crate_description!())
        .version(format!("v{}", crate_version!()))
        .subcommand_required(true)
        .arg_required_else_help(true)
        .name("geni")
        .author(crate_authors!())
        .arg(
            Arg::new("env-file")
                .long("env-file")
                .global(true)
                .value_name("PATH")
                .value_parser(value_parser!(PathBuf))
                .action(ArgAction::Append)
                .help("Load environment variables from the specified file (can be repeated)"),
        )
        .args(database_args())
        .subcommands([
            Command::new("new")
                .about("Create new migration")
                .arg(Arg::new("name").required(true).index(1)),
            Command::new("up").about("Migrate to the latest version"),
            Command::new("down")
                .about("Rollback to last migration")
                .arg(
                    Arg::new("amount")
                        .short('a')
                        .long("amount")
                        .help("Amount of migrations to rollback")
                        .action(ArgAction::Set)
                        .num_args(0..=1),
                ),
            Command::new("create").about("Create database"),
            Command::new("drop").about("Drop database"),
            Command::new("status")
                .about("Show current migrations to apply")
                .arg(
                    Arg::new("verbose")
                        .short('v')
                        .long("verbose")
                        .help("Include migration content for the non applied migrations")
                        .action(ArgAction::Set)
                        .num_args(0..=1),
                ),
            Command::new("dump").about("Dump database structure"),
        ])
}

fn format_env_file_error(path: &Path, err: dotenvy::Error) -> anyhow::Error {
    match err {
        dotenvy::Error::Io(io_err) => anyhow::Error::new(io_err)
            .context(format!("failed to read env file '{}'", path.display())),
        dotenvy::Error::LineParse(_, index) => anyhow::anyhow!(
            "failed to parse env file '{}' near character {}",
            path.display(),
            index
        ),
        other => anyhow::Error::new(other)
            .context(format!("failed to load env file '{}'", path.display())),
    }
}

fn parse_env_files<I, P>(paths: I) -> Result<HashMap<String, String>>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let mut values = HashMap::new();

    for path in paths {
        let path = path.as_ref();
        let iter = dotenvy::from_path_iter(path).map_err(|err| format_env_file_error(path, err))?;

        for item in iter {
            let (key, value) = item.map_err(|err| format_env_file_error(path, err))?;
            values.insert(key, value);
        }
    }

    Ok(values)
}

pub(crate) fn load_env_files_from_matches(matches: &ArgMatches) -> Result<bool> {
    let Some(paths) = matches.get_many::<PathBuf>("env-file") else {
        return Ok(false);
    };

    let values = parse_env_files(paths)?;
    for (key, value) in values {
        if env::var_os(&key).is_none() {
            env::set_var(&key, value);
        }
    }

    Ok(true)
}

pub fn database_options(matches: &ArgMatches) -> Result<DatabaseOptions> {
    let database_url = matches
        .get_one::<String>("database-url")
        .cloned()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("missing DATABASE_URL env variable or --database-url flag")
        })?;

    let ssh_host = matches.get_one::<String>("ssh-host").cloned();
    let ssh_user = matches.get_one::<String>("ssh-user").cloned();
    let ssh_port = matches.get_one::<u16>("ssh-port").copied();
    let ssh_identity_file = matches.get_one::<PathBuf>("ssh-identity-file").cloned();
    let ssh_local_port = matches.get_one::<u16>("ssh-local-port").copied();
    let ssh_remote_host = matches.get_one::<String>("ssh-remote-host").cloned();
    let ssh_remote_port = matches.get_one::<u16>("ssh-remote-port").copied();

    let has_ssh_settings = ssh_user.is_some()
        || ssh_port.is_some()
        || ssh_identity_file.is_some()
        || ssh_local_port.is_some()
        || ssh_remote_host.is_some()
        || ssh_remote_port.is_some();

    if ssh_host.is_none() && has_ssh_settings {
        bail!("SSH tunnel settings were provided without --ssh-host or DATABASE_SSH_HOST");
    }

    let tunnel = ssh_host.map(|ssh_host| SshTunnelConfig {
        ssh_host,
        ssh_user,
        ssh_port,
        ssh_identity_file,
        local_port: ssh_local_port,
        remote_host: ssh_remote_host,
        remote_port: ssh_remote_port,
    });

    Ok(DatabaseOptions {
        database_url,
        database_token: database_token(),
        wait_timeout: wait_timeout(),
        tunnel,
    })
}

pub async fn resolve_database_connection(
    matches: &ArgMatches,
) -> Result<ResolvedDatabaseConnection> {
    database_options(matches)?.resolve().await
}

fn database_args() -> [Arg; 8] {
    [
        Arg::new("database-url")
            .long("database-url")
            .global(true)
            .env("DATABASE_URL")
            .help("Database URL used for commands that connect to a database"),
        Arg::new("ssh-host")
            .long("ssh-host")
            .global(true)
            .env("DATABASE_SSH_HOST")
            .help("SSH host or ~/.ssh/config alias used to open a tunnel"),
        Arg::new("ssh-user")
            .long("ssh-user")
            .global(true)
            .env("DATABASE_SSH_USER")
            .help("SSH username override; omit to use OpenSSH config/defaults"),
        Arg::new("ssh-port")
            .long("ssh-port")
            .global(true)
            .env("DATABASE_SSH_PORT")
            .value_parser(value_parser!(u16))
            .help("SSH port override; omit to use OpenSSH config/defaults"),
        Arg::new("ssh-identity-file")
            .long("ssh-identity-file")
            .global(true)
            .env("DATABASE_SSH_IDENTITY_FILE")
            .value_parser(value_parser!(PathBuf))
            .help("SSH identity file override; omit to use ssh-agent or IdentityAgent from OpenSSH config"),
        Arg::new("ssh-local-port")
            .long("ssh-local-port")
            .global(true)
            .env("DATABASE_SSH_LOCAL_PORT")
            .value_parser(value_parser!(u16))
            .help("Local port to bind for the SSH tunnel"),
        Arg::new("ssh-remote-host")
            .long("ssh-remote-host")
            .global(true)
            .env("DATABASE_SSH_REMOTE_HOST")
            .help("Remote host reachable from the SSH server; defaults to the DATABASE_URL host"),
        Arg::new("ssh-remote-port")
            .long("ssh-remote-port")
            .global(true)
            .env("DATABASE_SSH_REMOTE_PORT")
            .value_parser(value_parser!(u16))
            .help("Remote port reachable from the SSH server; defaults to the DATABASE_URL port"),
    ]
}

pub fn migration_folder() -> String {
    if let Ok(v) = env::var("DATABASE_MIGRATIONS_FOLDER") {
        if !v.is_empty() {
            return v;
        }
    }

    "./migrations".to_string()
}

pub fn database_token() -> Option<String> {
    if let Ok(v) = env::var("DATABASE_TOKEN") {
        if !v.is_empty() {
            return Some(v);
        }
    }

    None
}

pub fn wait_timeout() -> usize {
    if let Ok(v) = env::var("DATABASE_WAIT_TIMEOUT") {
        if !v.is_empty() {
            if let Ok(v) = v.parse::<usize>() {
                return v;
            }
        }
    }

    30
}

pub fn dump_schema_file() -> bool {
    if let Ok(v) = env::var("DATABASE_NO_DUMP_SCHEMA") {
        if v == "true" {
            return false;
        }
    }

    true
}

pub fn schema_file() -> String {
    if let Ok(v) = env::var("DATABASE_SCHEMA_FILE") {
        if !v.is_empty() {
            return v;
        }
    }

    "schema.sql".to_string()
}

pub fn migrations_table() -> String {
    if let Ok(v) = env::var("DATABASE_MIGRATIONS_TABLE") {
        if !v.is_empty() {
            return v;
        }
    }

    "schema_migrations".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use std::env;
    use std::ffi::OsString;
    use std::path::PathBuf;

    struct EnvGuard {
        key: &'static str,
        previous: Option<OsString>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = env::var_os(key);
            env::set_var(key, value);
            Self { key, previous }
        }

        fn unset(key: &'static str) -> Self {
            let previous = env::var_os(key);
            env::remove_var(key);
            Self { key, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => env::set_var(self.key, value),
                None => env::remove_var(self.key),
            }
        }
    }

    #[test]
    fn test_new_subcommand_does_not_require_database_url() {
        let matches = cli_command()
            .try_get_matches_from(["geni", "new", "create_users"])
            .unwrap();

        assert_eq!(matches.subcommand_name(), Some("new"));
    }

    #[test]
    #[serial]
    fn test_database_url_cli_overrides_env() {
        let _database_url = EnvGuard::set(
            "DATABASE_URL",
            "postgres://env:env@env.internal:5432/env_db?sslmode=disable",
        );

        let matches = cli_command()
            .try_get_matches_from([
                "geni",
                "--database-url",
                "postgres://cli:cli@cli.internal:5432/cli_db?sslmode=disable",
                "up",
            ])
            .unwrap();

        let options = database_options(&matches).unwrap();
        assert_eq!(
            options.database_url,
            "postgres://cli:cli@cli.internal:5432/cli_db?sslmode=disable"
        );
    }

    #[test]
    #[serial]
    fn test_database_url_env_fallback() {
        let _database_url = EnvGuard::set(
            "DATABASE_URL",
            "postgres://env:env@env.internal:5432/env_db?sslmode=disable",
        );

        let matches = cli_command().try_get_matches_from(["geni", "up"]).unwrap();
        let options = database_options(&matches).unwrap();

        assert_eq!(
            options.database_url,
            "postgres://env:env@env.internal:5432/env_db?sslmode=disable"
        );
    }

    #[test]
    #[serial]
    fn test_database_options_requires_database_url() {
        let _database_url = EnvGuard::unset("DATABASE_URL");

        let matches = cli_command().try_get_matches_from(["geni", "up"]).unwrap();
        let error = database_options(&matches).unwrap_err();

        assert_eq!(
            error.to_string(),
            "missing DATABASE_URL env variable or --database-url flag"
        );
    }

    #[test]
    #[serial]
    fn test_database_options_requires_ssh_host_for_partial_ssh_config() {
        let _database_url = EnvGuard::set(
            "DATABASE_URL",
            "postgres://env:env@env.internal:5432/env_db?sslmode=disable",
        );

        let matches = cli_command()
            .try_get_matches_from(["geni", "--ssh-user", "deploy", "up"])
            .unwrap();

        let error = database_options(&matches).unwrap_err();
        assert_eq!(
            error.to_string(),
            "SSH tunnel settings were provided without --ssh-host or DATABASE_SSH_HOST"
        );
    }

    #[test]
    #[serial]
    fn test_database_options_parses_tunnel_from_args() {
        let _database_url = EnvGuard::unset("DATABASE_URL");
        let matches = cli_command()
            .try_get_matches_from([
                "geni",
                "--database-url",
                "postgres://user:password@db.internal:5432/app?sslmode=disable",
                "--ssh-host",
                "bastion",
                "--ssh-user",
                "deploy",
                "--ssh-port",
                "2202",
                "--ssh-identity-file",
                "/tmp/id_ed25519",
                "--ssh-local-port",
                "6432",
                "--ssh-remote-host",
                "postgres.internal",
                "--ssh-remote-port",
                "5433",
                "up",
            ])
            .unwrap();

        let options = database_options(&matches).unwrap();

        assert_eq!(
            options.tunnel,
            Some(SshTunnelConfig {
                ssh_host: "bastion".to_string(),
                ssh_user: Some("deploy".to_string()),
                ssh_port: Some(2202),
                ssh_identity_file: Some(PathBuf::from("/tmp/id_ed25519")),
                local_port: Some(6432),
                remote_host: Some("postgres.internal".to_string()),
                remote_port: Some(5433),
            })
        );
    }

    #[test]
    #[serial]
    fn test_ssh_host_cli_overrides_env() {
        let _database_url = EnvGuard::set(
            "DATABASE_URL",
            "postgres://env:env@env.internal:5432/env_db?sslmode=disable",
        );
        let _ssh_host = EnvGuard::set("DATABASE_SSH_HOST", "env-bastion");

        let matches = cli_command()
            .try_get_matches_from(["geni", "--ssh-host", "cli-bastion", "up"])
            .unwrap();

        let options = database_options(&matches).unwrap();
        assert_eq!(options.tunnel.unwrap().ssh_host, "cli-bastion");
    }

    #[test]
    fn test_cli_parses_env_file_space_equals_and_multiple() {
        for args in [
            ["geni", "--env-file", ".env", "--env-file=.env.local", "up"],
            ["geni", "up", "--env-file", ".env", "--env-file=.env.local"],
        ] {
            let matches = cli_command().try_get_matches_from(args).unwrap();
            let paths: Vec<PathBuf> = matches
                .get_many::<PathBuf>("env-file")
                .unwrap()
                .cloned()
                .collect();
            assert_eq!(
                paths,
                vec![PathBuf::from(".env"), PathBuf::from(".env.local")]
            );
        }
    }

    #[test]
    fn test_cli_help_succeeds_even_with_missing_env_file() {
        let err = cli_command()
            .try_get_matches_from(["geni", "--env-file", "missing.env", "--help"])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    #[test]
    fn test_parse_env_files_later_file_overrides_earlier() {
        let dir = tempfile::TempDir::new().unwrap();
        let first = dir.path().join("first.env");
        let second = dir.path().join("second.env");

        std::fs::write(
            &first,
            "DATABASE_URL=sqlite://./first.sqlite\nDATABASE_MIGRATIONS_TABLE=first_table\n",
        )
        .unwrap();
        std::fs::write(&second, "DATABASE_URL=sqlite://./second.sqlite\n").unwrap();

        let parsed = parse_env_files(&[first, second]).unwrap();
        assert_eq!(
            parsed.get("DATABASE_URL").map(String::as_str),
            Some("sqlite://./second.sqlite")
        );
        assert_eq!(
            parsed.get("DATABASE_MIGRATIONS_TABLE").map(String::as_str),
            Some("first_table")
        );
    }

    #[test]
    fn test_parse_env_files_missing_file_returns_error() {
        let dir = tempfile::TempDir::new().unwrap();
        let missing = dir.path().join("does-not-exist.env");

        let err = parse_env_files(std::slice::from_ref(&missing)).unwrap_err();
        assert!(err.to_string().contains("failed to read env file"));
        assert!(err.to_string().contains(&missing.display().to_string()));
    }

    #[test]
    fn test_parse_env_files_malformed_file_does_not_leak_secret() {
        let dir = tempfile::TempDir::new().unwrap();
        let bad = dir.path().join("bad.env");
        std::fs::write(&bad, "DATABASE_URL=\"super-secret-password\n").unwrap();

        let err = parse_env_files(&[bad]).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("failed to parse env file"));
        assert!(!msg.contains("super-secret-password"));
    }

    #[test]
    #[serial]
    fn test_load_env_files_preserves_existing_env_and_cli_override() {
        let _database_url = EnvGuard::unset("DATABASE_URL");
        let _migrations_table = EnvGuard::set("DATABASE_MIGRATIONS_TABLE", "from_process_env");
        let _migrations_folder = EnvGuard::unset("DATABASE_MIGRATIONS_FOLDER");

        let dir = tempfile::TempDir::new().unwrap();
        let env_path = dir.path().join("custom.env");
        std::fs::write(
            &env_path,
            "DATABASE_URL=sqlite://./from_file.sqlite\nDATABASE_MIGRATIONS_TABLE=from_file\nDATABASE_MIGRATIONS_FOLDER=./custom_migrations\n",
        )
        .unwrap();

        let args = [
            "geni".to_string(),
            "--env-file".to_string(),
            env_path.display().to_string(),
            "up".to_string(),
        ];
        let initial_matches = cli_command().try_get_matches_from(&args).unwrap();
        assert!(load_env_files_from_matches(&initial_matches).unwrap());

        let matches = cli_command().try_get_matches_from(&args).unwrap();
        let options = database_options(&matches).unwrap();

        assert_eq!(options.database_url, "sqlite://./from_file.sqlite");
        assert_eq!(migrations_table(), "from_process_env");
        assert_eq!(migration_folder(), "./custom_migrations");

        // CLI flag still takes highest precedence over both env file and process env
        let cli_args = [
            "geni".to_string(),
            "--env-file".to_string(),
            env_path.display().to_string(),
            "--database-url".to_string(),
            "sqlite://./from_cli.sqlite".to_string(),
            "up".to_string(),
        ];
        let cli_matches = cli_command().try_get_matches_from(&cli_args).unwrap();
        let cli_options = database_options(&cli_matches).unwrap();
        assert_eq!(cli_options.database_url, "sqlite://./from_cli.sqlite");
    }
}
