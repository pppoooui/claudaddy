use std::time::Duration;

use claudaddy_core::Utf8StreamDecoder;
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
pub struct VmAgentStreamPayload {
    pub profile_id: String,
    pub event: Value,
    pub request_id: Option<String>,
}

fn loopback_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(4))
        .build()
        .map_err(|e| format!("无法创建本地代理客户端: {e}"))
}

pub async fn get_json(
    port: u16,
    token: &str,
    path: &str,
    timeout: Duration,
) -> Result<Value, String> {
    let client = loopback_client()?;
    let url = format!("http://127.0.0.1:{port}{path}");
    let mut req = client.get(&url).timeout(timeout);
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("无法连接虚拟机 Agent 服务: {e}"))?;
    let status = resp.status();
    let val: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析虚拟机 Agent 响应失败: {e}"))?;
    if !status.is_success() {
        let msg = val
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("请求失败");
        return Err(format!("{msg} (HTTP {})", status.as_u16()));
    }
    Ok(val)
}

pub async fn post_json(
    port: u16,
    token: &str,
    path: &str,
    body: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let client = loopback_client()?;
    let url = format!("http://127.0.0.1:{port}{path}");
    let mut req = client.post(&url).timeout(timeout).json(&body);
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("无法连接虚拟机 Agent 服务: {e}"))?;
    let status = resp.status();
    let val: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析虚拟机 Agent 响应失败: {e}"))?;
    if !status.is_success() {
        let msg = val
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("请求失败");
        return Err(format!("{msg} (HTTP {})", status.as_u16()));
    }
    Ok(val)
}

/// Consume an NDJSON HTTP response stream and emit parsed JSON events.
/// Never fabricates a successful `exit_code: 0` when the stream ends without a terminal
/// `done` or `stream_end` event; instead emits an explicit error + `interrupted: true`.
async fn pump_ndjson_response<F>(resp: reqwest::Response, mut emit_event: F)
where
    F: FnMut(Value),
{
    let mut stream = resp.bytes_stream();
    let mut decoder = Utf8StreamDecoder::new();
    let mut line_buf = String::new();
    let mut saw_terminal = false;
    let mut emitted_error = false;

    while let Some(chunk_res) = stream.next().await {
        match chunk_res {
            Ok(bytes) => {
                let text = decoder.push(&bytes);
                if text.is_empty() {
                    continue;
                }
                line_buf.push_str(&text);
                while let Some(nl) = line_buf.find('\n') {
                    let line = line_buf[..nl].trim().to_string();
                    line_buf.drain(..=nl);
                    if line.is_empty() {
                        continue;
                    }
                    if let Ok(ev) = serde_json::from_str::<Value>(&line) {
                        if matches!(
                            ev.get("type").and_then(Value::as_str),
                            Some("done" | "stream_end")
                        ) {
                            saw_terminal = true;
                        }
                        if ev.get("type").and_then(Value::as_str) == Some("error") {
                            emitted_error = true;
                        }
                        emit_event(ev);
                    }
                }
            }
            Err(e) => {
                emitted_error = true;
                emit_event(json!({
                    "type": "error",
                    "message": format!("流式连接中断: {e}")
                }));
                break;
            }
        }
    }

    let tail = decoder.finish();
    if !tail.is_empty() {
        line_buf.push_str(&tail);
    }
    let rem = line_buf.trim();
    if !rem.is_empty()
        && let Ok(ev) = serde_json::from_str::<Value>(rem)
    {
        if matches!(
            ev.get("type").and_then(Value::as_str),
            Some("done" | "stream_end")
        ) {
            saw_terminal = true;
        }
        if ev.get("type").and_then(Value::as_str) == Some("error") {
            emitted_error = true;
        }
        emit_event(ev);
    }

    if !saw_terminal {
        if !emitted_error {
            emit_event(json!({
                "type": "error",
                "message": "流式输出在收到结束信号前意外中断"
            }));
        }
        emit_event(json!({
            "type": "stream_end",
            "exit_code": 1,
            "interrupted": true
        }));
    }
}

pub async fn post_ndjson_stream(
    app: AppHandle,
    event_name: &'static str,
    profile_id: String,
    port: u16,
    token: String,
    path: &'static str,
    body: Value,
) -> Result<(), String> {
    let client = loopback_client()?;
    let url = format!("http://127.0.0.1:{port}{path}");
    let mut req = client.post(&url).json(&body);
    if !token.is_empty() {
        req = req.bearer_auth(&token);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("无法连接虚拟机 Agent 服务: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| format!("请求失败 (HTTP {status})"));
        return Err(msg);
    }

    let request_id = body.get("request_id").and_then(Value::as_str).map(str::to_owned);
    tokio::spawn(async move {
        pump_ndjson_response(resp, |ev| {
            let _ = app.emit(
                event_name,
                VmAgentStreamPayload {
                    profile_id: profile_id.clone(),
                    event: ev,
                    request_id: request_id.clone(),
                },
            );
        })
        .await;
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn premature_eof_emits_error_and_nonzero_interrupted_stream_end() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = sock.read(&mut req_buf).await;
            let body = "{\"type\":\"delta\",\"text\":\"partial\"}\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let resp = loopback_client()
            .unwrap()
            .post(format!("http://127.0.0.1:{port}/v1/chat/stream"))
            .send()
            .await
            .unwrap();
        let mut events = Vec::new();
        pump_ndjson_response(resp, |ev| events.push(ev)).await;

        assert_eq!(events.len(), 3);
        assert_eq!(events[0]["type"], "delta");
        assert_eq!(events[1]["type"], "error");
        assert_eq!(events[2]["type"], "stream_end");
        assert_eq!(events[2]["exit_code"], 1);
        assert_eq!(events[2]["interrupted"], true);
    }

    #[tokio::test]
    async fn explicit_terminal_event_does_not_emit_synthetic_interruption() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = sock.read(&mut req_buf).await;
            let body = "{\"type\":\"stream_end\",\"exit_code\":0}\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let resp = loopback_client()
            .unwrap()
            .post(format!("http://127.0.0.1:{port}/v1/chat/stream"))
            .send()
            .await
            .unwrap();
        let mut events = Vec::new();
        pump_ndjson_response(resp, |ev| events.push(ev)).await;

        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["type"], "stream_end");
        assert_eq!(events[0]["exit_code"], 0);
    }
}
