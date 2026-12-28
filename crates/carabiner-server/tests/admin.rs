/// 作ったばかりのデータベースに対して `carabiner` を実行する
struct Carabiner {
    directory: std::path::PathBuf,
}

impl Carabiner {
    fn new(name: &str) -> Self {
        let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("cannot create the test directory");
        let carabiner = Self { directory };
        assert!(carabiner.run(&["migrate"]).status.success());
        carabiner
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_carabiner"))
            .args(args)
            .current_dir(&self.directory)
            .env("DATABASE_URL", "sqlite:carabiner.db")
            .env("CARABINER_ORIGIN", "https://carabiner.example")
            .output()
            .expect("cannot run carabiner")
    }
}

fn password(output: &std::process::Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("password: ").map(str::to_owned))
        .expect("the password is not shown")
}

#[test]
fn reset_password_shows_a_new_password() {
    let carabiner = Carabiner::new("reset_password");
    let first = password(&carabiner.run(&["admin", "create", "alice"]));

    let second = password(&carabiner.run(&["admin", "reset-password", "alice"]));

    assert_ne!(first, second);
}

#[test]
fn a_used_username_is_refused() {
    let carabiner = Carabiner::new("used_username");
    password(&carabiner.run(&["admin", "create", "alice"]));

    let output = carabiner.run(&["admin", "create", "Alice"]);

    assert!(!output.status.success());
}

#[test]
fn an_unknown_user_cannot_become_an_administrator() {
    let carabiner = Carabiner::new("unknown_user");

    let output = carabiner.run(&["admin", "promote", "alice"]);

    assert!(!output.status.success());
}
