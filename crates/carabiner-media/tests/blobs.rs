use carabiner_domain::{MediaKey, port::Blobs};

async fn assert_stores_blobs(blobs: impl Blobs) {
    let key = MediaKey::parse("0123456789abcdef0123456789abcdef").expect("a valid key");
    assert_eq!(blobs.get(&key).await.expect("get must succeed"), None);

    blobs
        .put(&key, b"picture".to_vec())
        .await
        .expect("put must succeed");
    assert_eq!(
        blobs.get(&key).await.expect("get must succeed").as_deref(),
        Some(&b"picture"[..]),
    );

    blobs.delete(&key).await.expect("delete must succeed");
    assert_eq!(blobs.get(&key).await.expect("get must succeed"), None);
    blobs
        .delete(&key)
        .await
        .expect("deleting a missing blob must succeed");
}

#[tokio::test]
async fn directory_stores_blobs() {
    let parent = tempfile::tempdir().expect("a temporary directory");

    assert_stores_blobs(carabiner_media::FileBlobs::new(parent.path().join("media"))).await;
}

#[tokio::test]
async fn s3_stores_blobs() {
    let root = tempfile::tempdir().expect("a temporary directory");
    std::fs::create_dir(root.path().join("media")).expect("the bucket must be created");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    let _server = tokio::process::Command::new("versitygw")
        .args(["--access", "access", "--secret", "secret"])
        .args(["--region", "test-region"])
        .args(["--port", &format!("127.0.0.1:{port}"), "posix", "--nometa"])
        .arg(root.path())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("versitygw must be installed; `nix develop` provides it");
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("versitygw must start");

    let blobs = carabiner_media::S3Blobs::new(carabiner_media::S3Settings {
        endpoint: format!("http://127.0.0.1:{port}"),
        region: "test-region".to_owned(),
        bucket: "media".to_owned(),
        access_key: "access".to_owned(),
        secret_key: "secret".to_owned(),
        path_style: true,
    })
    .expect("the settings must be valid");
    assert_stores_blobs(blobs).await;
}
