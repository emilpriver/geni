use std::fs;
use std::process::Command;
use tempfile::TempDir;

fn geni_command() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_geni"));
    for key in [
        "DATABASE_URL",
        "DATABASE_TOKEN",
        "DATABASE_MIGRATIONS_FOLDER",
        "DATABASE_MIGRATIONS_TABLE",
        "DATABASE_SCHEMA_FILE",
        "DATABASE_NO_DUMP_SCHEMA",
        "DATABASE_WAIT_TIMEOUT",
        "DATABASE_SSH_HOST",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

#[test]
fn test_cli_env_file_runs_sqlite_migrations() {
    let tmp = TempDir::new().unwrap();
    let migrations_dir = tmp.path().join("custom_migrations");
    fs::create_dir_all(&migrations_dir).unwrap();
    fs::write(
        migrations_dir.join("1700000000_create_items.up.sql"),
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n",
    )
    .unwrap();
    fs::write(
        migrations_dir.join("1700000000_create_items.down.sql"),
        "DROP TABLE items;\n",
    )
    .unwrap();

    let db_path = tmp.path().join("app.sqlite");
    let env_file = tmp.path().join("dev.env");
    fs::write(
        &env_file,
        format!(
            "DATABASE_URL=sqlite://{}\nDATABASE_MIGRATIONS_FOLDER={}\nDATABASE_NO_DUMP_SCHEMA=true\n",
            db_path.display(),
            migrations_dir.display()
        ),
    )
    .unwrap();

    let output = geni_command()
        .current_dir(tmp.path())
        .args(["--env-file", env_file.to_str().unwrap(), "up"])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "expected success, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(db_path.exists(), "SQLite database file should be created");
}

#[test]
fn test_cli_does_not_autoload_dotenv_without_flag() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("ignored.sqlite");
    fs::write(
        tmp.path().join(".env"),
        format!("DATABASE_URL=sqlite://{}\n", db_path.display()),
    )
    .unwrap();

    let output = geni_command()
        .current_dir(tmp.path())
        .arg("status")
        .output()
        .unwrap();

    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("missing DATABASE_URL"),
        "expected missing DATABASE_URL when --env-file is not passed, got: {combined}"
    );
    assert!(!db_path.exists());
}

#[test]
fn test_cli_env_file_process_env_and_cli_flag_precedence() {
    let tmp = TempDir::new().unwrap();
    let migrations_dir = tmp.path().join("migrations");
    fs::create_dir_all(&migrations_dir).unwrap();
    fs::write(
        migrations_dir.join("1700000000_init.up.sql"),
        "CREATE TABLE items (id INTEGER PRIMARY KEY);\n",
    )
    .unwrap();

    let file_db = tmp.path().join("from_file.sqlite");
    let env_db = tmp.path().join("from_env.sqlite");
    let cli_db = tmp.path().join("from_cli.sqlite");
    let env_file = tmp.path().join("test.env");
    fs::write(
        &env_file,
        format!(
            "DATABASE_URL=sqlite://{}\nDATABASE_MIGRATIONS_FOLDER={}\nDATABASE_NO_DUMP_SCHEMA=true\n",
            file_db.display(),
            migrations_dir.display()
        ),
    )
    .unwrap();

    // Process env overrides --env-file
    let env_out = geni_command()
        .current_dir(tmp.path())
        .env("DATABASE_URL", format!("sqlite://{}", env_db.display()))
        .args(["up", "--env-file", env_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        env_out.status.success(),
        "stdout: {}, stderr: {}",
        String::from_utf8_lossy(&env_out.stdout),
        String::from_utf8_lossy(&env_out.stderr)
    );
    assert!(env_db.exists());
    assert!(!file_db.exists());

    // CLI flag overrides both process env and --env-file
    let cli_out = geni_command()
        .current_dir(tmp.path())
        .env("DATABASE_URL", format!("sqlite://{}", env_db.display()))
        .args([
            "--env-file",
            env_file.to_str().unwrap(),
            "--database-url",
            &format!("sqlite://{}", cli_db.display()),
            "up",
        ])
        .output()
        .unwrap();
    assert!(
        cli_out.status.success(),
        "stdout: {}, stderr: {}",
        String::from_utf8_lossy(&cli_out.stdout),
        String::from_utf8_lossy(&cli_out.stderr)
    );
    assert!(cli_db.exists());
    assert!(!file_db.exists());
}

#[test]
fn test_cli_env_file_missing_and_malformed_fail_cleanly() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("missing.env");

    let missing_out = geni_command()
        .args(["--env-file", missing.to_str().unwrap(), "status"])
        .output()
        .unwrap();
    assert!(!missing_out.status.success());
    let missing_msg = format!(
        "{}{}",
        String::from_utf8_lossy(&missing_out.stdout),
        String::from_utf8_lossy(&missing_out.stderr)
    );
    assert!(missing_msg.contains("failed to read env file"));

    let malformed = tmp.path().join("malformed.env");
    fs::write(&malformed, "DATABASE_TOKEN=\"top-secret-token\n").unwrap();

    let bad_out = geni_command()
        .args(["--env-file", malformed.to_str().unwrap(), "status"])
        .output()
        .unwrap();
    assert!(!bad_out.status.success());
    let bad_msg = format!(
        "{}{}",
        String::from_utf8_lossy(&bad_out.stdout),
        String::from_utf8_lossy(&bad_out.stderr)
    );
    assert!(bad_msg.contains("failed to parse env file"));
    assert!(!bad_msg.contains("top-secret-token"));
}
