use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::routing::{get, post};
use serde_json::{Value, json};

const QUEUE: &str = "projects/p/locations/l/queues/q";

/// メタデータサーバーと Cloud Tasks の代わり。作られたタスクを覚える。
async fn start_google(tasks: Arc<Mutex<Vec<Value>>>) -> String {
    let router = axum::Router::new()
        .route(
            "/computeMetadata/v1/instance/service-accounts/default/token",
            get(|| async { Json(json!({ "access_token": "token" })) }),
        )
        .route(
            &format!("/v2/{QUEUE}/tasks"),
            post(async move |Json(body): Json<Value>| {
                tasks.lock().unwrap().push(body["task"].clone());
                Json(body)
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router).await });
    address
}

#[tokio::test]
async fn a_woken_process_runs_jobs_and_asks_to_be_woken_for_the_next_one() {
    let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cloud_tasks");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let tasks = Arc::default();
    let google = start_google(Arc::clone(&tasks)).await;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port();
    let carabiner = |command: &str| {
        let mut process = tokio::process::Command::new(env!("CARGO_BIN_EXE_carabiner"));
        process
            .arg(command)
            .current_dir(&directory)
            .env("DATABASE_URL", "sqlite:carabiner.db")
            .env("CARABINER_ORIGIN", "https://carabiner.example")
            .env("CARABINER_LISTEN", format!("127.0.0.1:{port}"))
            .env("CARABINER_CLOUD_TASKS_QUEUE", QUEUE)
            .env("CARABINER_CLOUD_TASKS_API", format!("http://{google}"))
            .env("CARABINER_JOBS_TOKEN", "secret")
            .env("GCE_METADATA_HOST", &google)
            .kill_on_drop(true);
        process
    };
    assert!(carabiner("migrate").status().await.unwrap().success());
    let _server = carabiner("serve").spawn().unwrap();
    let http = reqwest::Client::new();
    let wake = async |token: &str| {
        let url = format!("http://127.0.0.1:{port}/internal/run-jobs");
        let request = http.post(url).header("x-carabiner-jobs-token", token);
        loop {
            match request.try_clone().unwrap().send().await {
                Err(error) if error.is_connect() => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                response => break response.unwrap().status(),
            }
        }
    };

    assert_eq!(wake("wrong").await, 403);
    assert!(tasks.lock().unwrap().is_empty());

    // 掃除を実行し、1 時間後の次の掃除のために起こしてもらう
    assert_eq!(wake("secret").await, 200);
    let tasks = tasks.lock().unwrap();
    let request = &tasks[0]["httpRequest"];
    assert_eq!(
        request["url"],
        "https://carabiner.example/internal/run-jobs"
    );
    assert_eq!(request["headers"]["x-carabiner-jobs-token"], "secret");
    let time: jiff::Timestamp = tasks[0]["scheduleTime"].as_str().unwrap().parse().unwrap();
    let after = time.as_second() - jiff::Timestamp::now().as_second();
    assert!((3500..=3601).contains(&after), "{after}");
}
