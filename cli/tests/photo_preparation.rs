#![cfg(debug_assertions)]

use image::{Rgb, RgbImage};
use std::{
    io::ErrorKind,
    net::Ipv4Addr,
    path::Path,
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    process::Command,
    time::timeout,
};

#[tokio::test]
async fn prepare_every_expected_variant_offline_makes_no_upload_request() {
    let dir = tempfile::tempdir().unwrap();
    RgbImage::from_pixel(12, 8, Rgb([40, 80, 120]))
        .save(dir.path().join("source.jpg"))
        .unwrap();

    let (output, request) = debug_compression_with_s3_probe(dir.path()).await;

    assert!(output.status.success(), "{output:?}");
    let files = std::fs::read_dir(dir.path().join("__debug_compression__")).unwrap();
    assert_eq!(files.count(), 8);
    assert_eq!(request, None, "Preparation contacted S3");
}

async fn debug_compression_with_s3_probe(dir: &Path) -> (Output, Option<String>) {
    let s3 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let endpoint = format!("http://{}", s3.local_addr().unwrap());
    let mut command = Command::new(env!("CARGO_BIN_EXE_cli-victorhqc-com"));
    command
        .current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .env("AWS_ENDPOINT_URL", &endpoint)
        .env("AWS_ENDPOINT_URL_S3", &endpoint)
        .env("AWS_BUCKET_NAME", "photo-preparation-test")
        .env("AWS_REGION", "us-east-1")
        .env("AWS_ACCESS_KEY_ID", "test-access-key")
        .env("AWS_SECRET_ACCESS_KEY", "test-secret-key")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .env("AWS_MAX_ATTEMPTS", "1")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .args(["debug-compression", "--source", "source.jpg"]);

    timeout(Duration::from_secs(60), async {
        let output = command.output();
        tokio::pin!(output);
        let mut request = None;
        let output = loop {
            tokio::select! {
                connection = s3.accept() => {
                    let request_line = reject_request(connection.unwrap().0).await;
                    request.get_or_insert(request_line);
                }
                result = &mut output => break result.unwrap(),
            }
        };
        // The child can exit before the select accepts a pending connection.
        match s3.into_std().unwrap().accept() {
            Ok(_) => {
                request.get_or_insert_with(|| "pending TCP connection".to_owned());
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) => panic!("Failed to inspect the S3 listener: {error}"),
        }
        (output, request)
    })
    .await
    .expect("debug-compression did not exit")
}

async fn reject_request(mut stream: TcpStream) -> String {
    let mut reader = BufReader::new(&mut stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await.unwrap();
    let mut header = String::new();
    loop {
        header.clear();
        if reader.read_line(&mut header).await.unwrap() == 0 || header == "\r\n" {
            break;
        }
    }
    stream
        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    request_line.trim_end().to_owned()
}
