use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

type RecordedPosts = Vec<(String, Value)>;

pub(crate) struct MockReply {
    delay: Duration,
    response: Option<(String, String, String)>,
}

impl MockReply {
    pub(crate) fn drop_connection() -> Self {
        Self { delay: Duration::ZERO, response: None }
    }

    pub(crate) fn send(status: &str, headers: &str, body: &str) -> Self {
        Self {
            delay: Duration::ZERO,
            response: Some((status.to_string(), headers.to_string(), body.to_string())),
        }
    }

    pub(crate) fn delayed(delay: Duration, status: &str, headers: &str, body: &str) -> Self {
        Self { delay, response: Some((status.to_string(), headers.to_string(), body.to_string())) }
    }
}

/// A mock reads the actual POST, so a missing response models a request whose
/// acceptance is unknown, not a failure before the server received it.
pub(crate) async fn mock_posts(
    replies: Vec<MockReply>,
) -> (String, tokio::task::JoinHandle<RecordedPosts>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for reply in replies {
            let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .expect("no IR submission reached the mock")
                .unwrap();
            let mut reader = BufReader::new(stream);
            let mut request_line = String::new();
            reader.read_line(&mut request_line).await.unwrap();
            let mut body_len = 0;
            loop {
                let mut header = String::new();
                assert!(reader.read_line(&mut header).await.unwrap() > 0);
                if header == "\r\n" {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("Content-Length")
                {
                    body_len = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; body_len];
            reader.read_exact(&mut body).await.unwrap();
            requests.push((request_line, serde_json::from_slice(&body).unwrap()));
            if !reply.delay.is_zero() {
                tokio::time::sleep(reply.delay).await;
            }
            if let Some((status, headers, body)) = reply.response {
                let response = format!(
                    "HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                reader.get_mut().write_all(response.as_bytes()).await.unwrap();
            }
        }
        requests
    });
    (base_url, task)
}
