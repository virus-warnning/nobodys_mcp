use std::process::Child;
use std::sync::{Mutex, OnceLock};

use futures_util::{SinkExt, StreamExt};
use rmcp::model::CallToolResult;
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use super::{error_result, text_result, ToolContext};

// ─── CDP Constants ───────────────────────────────────────────────────────────

const CDP_PORT: u16 = 9222;

// ─── Command / Response types ────────────────────────────────────────────────

enum CdpCommand {
    Navigate {
        url: String,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Evaluate {
        expression: String,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Click {
        selector: String,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Type {
        selector: String,
        text: String,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Query {
        selector: String,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Settle {
        ms: u64,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Status {
        reply: oneshot::Sender<Result<String, String>>,
    },
    Close {
        reply: oneshot::Sender<Result<String, String>>,
    },
}

// ─── Global session handle ───────────────────────────────────────────────────

static SESSION: OnceLock<Mutex<Option<mpsc::Sender<CdpCommand>>>> = OnceLock::new();

fn session_slot() -> &'static Mutex<Option<mpsc::Sender<CdpCommand>>> {
    SESSION.get_or_init(|| Mutex::new(None))
}

// ─── CDP Session ─────────────────────────────────────────────────────────────

struct CdpSession {
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    child: Option<Child>,
    msg_id: u64,
}

impl CdpSession {
    async fn spawn() -> Result<Self, String> {
        let browser = find_chromium();

        let mut child = std::process::Command::new(&browser)
            .args([
                "--headless=new",
                &format!("--remote-debugging-port={CDP_PORT}"),
                "--no-sandbox",
                "--disable-gpu",
                "--disable-dev-shm-usage",
                "--window-size=1920,1080",
                "--user-agent=Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
                "--accept-lang=zh-TW,zh;q=0.9,en;q=0.8",
                "about:blank",
            ])
            .spawn()
            .map_err(|e| format!("Failed to spawn {browser}: {e}"))?;

        let ws_url = Self::wait_for_devtools(&mut child).await?;

        let (ws, _) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .map_err(|e| {
                let _ = child.kill();
                format!("Failed to connect to CDP WebSocket {ws_url}: {e}")
            })?;

        let mut session = Self {
            ws,
            child: Some(child),
            msg_id: 0,
        };
        session.enable_domains().await?;

        Ok(session)
    }

    async fn wait_for_devtools(child: &mut Child) -> Result<String, String> {
        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{CDP_PORT}");

        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;

            if let Ok(Some(status)) = child.try_wait() {
                if status.success() {
                    return Err(format!(
                        "Chromium exited prematurely. \
                         Make sure chromium-browser or google-chrome is installed."
                    ));
                }
            }

            match client.get(format!("{base}/json/list")).send().await {
                Ok(resp) => {
                    if resp.status().is_success() {
                        let body: serde_json::Value =
                            resp.json().await.map_err(|e| format!("Invalid JSON: {e}"))?;
                        if let Some(pages) = body.as_array() {
                            if let Some(page) = pages.first() {
                                if let Some(ws) = page.get("webSocketDebuggerUrl") {
                                    return Ok(ws.as_str().unwrap().to_string());
                                }
                            }
                        }
                    }
                }
                Err(_) => continue,
            }
        }

        let _ = child.kill();
        Err("Timed out waiting for Chromium DevTools to start (10s)".into())
    }

    async fn enable_domains(&mut self) -> Result<(), String> {
        self.send_command("Page.enable", json!({})).await?;
        self.send_command("Runtime.enable", json!({})).await?;
        self.send_command("DOM.enable", json!({})).await?;
        self.send_command("Network.enable", json!({})).await?;
        Ok(())
    }

    async fn send_command(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.msg_id += 1;
        let id = self.msg_id;

        let msg = json!({
            "id": id,
            "method": method,
            "params": params,
        });

        self.ws
            .send(Message::Text(msg.to_string().into()))
            .await
            .map_err(|e| format!("CDP send failed: {e}"))?;

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let msg = tokio::time::timeout(remaining, self.ws.next())
                .await
                .map_err(|_| format!("CDP response timeout for {method}"))?
                .ok_or_else(|| format!("CDP WebSocket closed during {method}"))?
                .map_err(|e| format!("CDP WebSocket error: {e}"))?;

            let text = match msg {
                Message::Text(t) => t,
                _ => continue,
            };

            let val: serde_json::Value =
                serde_json::from_str(&text).map_err(|e| format!("Invalid CDP message: {e}"))?;

            if val.get("id").and_then(|v| v.as_u64()) == Some(id) {
                if let Some(error) = val.get("error") {
                    return Err(format!(
                        "CDP error in {method}: {}",
                        error
                            .get("message")
                            .and_then(|m| m.as_str())
                            .unwrap_or("unknown")
                    ));
                }
                return Ok(val.get("result").cloned().unwrap_or(serde_json::Value::Null));
            }
        }
    }

    async fn navigate(&mut self, url: &str) -> Result<String, String> {
        self.send_command("Page.navigate", json!({ "url": url }))
            .await?;

        tokio::time::sleep(std::time::Duration::from_millis(3000)).await;

        let title = self
            .eval_string("(function(){ return document.title || ''; })()")
            .await?;
        let status: u16 = self
            .eval_number(
                "(function(){ var e = performance.getEntriesByType('navigation'); return e.length > 0 ? e[0].responseStatus : 0; })()",
            )
            .await
            .unwrap_or(0) as u16;
        let final_url = self
            .eval_string("window.location.href")
            .await
            .unwrap_or_else(|_| url.to_string());

        if (400..600).contains(&status) {
            return Err(format!("HTTP {status} error navigating to {url}\nTitle: {title}"));
        }

        let status_str = if status == 0 {
            "N/A".to_string()
        } else {
            status.to_string()
        };
        Ok(format!(
            "Navigated to {url}\nURL: {final_url}\nStatus: {status_str}\nTitle: {title}"
        ))
    }

    async fn evaluate(&mut self, expression: &str) -> Result<String, String> {
        let result = self
            .send_command(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
            )
            .await?;

        if let Some(exception) = result.get("exceptionDetails") {
            let desc = exception
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(|d| d.as_str())
                .unwrap_or("Unknown JS exception");
            return Err(format!("JS evaluation error: {desc}"));
        }

        let val = result
            .get("result")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        Ok(serialize_cdp_value(&val))
    }

    async fn click(&mut self, selector: &str) -> Result<String, String> {
        let doc_node = self.get_document_node_id().await?;

        let result = self
            .send_command(
                "DOM.querySelector",
                json!({ "nodeId": doc_node, "selector": selector }),
            )
            .await?;

        let node_id = result
            .get("nodeId")
            .and_then(|n| n.as_u64())
            .filter(|&id| id > 0)
            .ok_or_else(|| format!("Element not found for selector: {selector}"))?;

        let box_result = self
            .send_command("DOM.getBoxModel", json!({ "nodeId": node_id }))
            .await?;

        let model = box_result
            .get("model")
            .and_then(|m| m.get("border"))
            .and_then(|b| b.as_array())
            .ok_or_else(|| format!("Could not get box model for: {selector}"))?;

        let x = (model[0].as_f64().unwrap() + model[4].as_f64().unwrap()) / 2.0;
        let y = (model[1].as_f64().unwrap() + model[5].as_f64().unwrap()) / 2.0;

        self.send_command(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": x, "y": y }),
        )
        .await?;
        self.send_command(
            "Input.dispatchMouseEvent",
            json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        )
        .await?;
        self.send_command(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        )
        .await?;

        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        Ok(format!("Clicked element: {selector}"))
    }

    async fn type_text(&mut self, selector: &str, text: &str) -> Result<String, String> {
        self.click(selector).await?;
        self.send_command("Input.insertText", json!({ "text": text }))
            .await?;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        Ok(format!("Typed into '{selector}'"))
    }

    async fn query(&mut self, selector: &str) -> Result<String, String> {
        let result = self
            .send_command(
                "Runtime.evaluate",
                json!({
                    "expression": format!(
                        "(function() {{ var el = document.querySelector('{sel}'); return el ? el.textContent : null; }})()",
                        sel = selector.replace('\'', "\\'"),
                    ),
                    "returnByValue": true,
                }),
            )
            .await?;

        match result
            .get("result")
            .and_then(|r| r.get("value"))
            .and_then(|v| v.as_str())
        {
            Some(text) => Ok(text.to_string()),
            None => Err(format!("Element not found or has no text for selector: {selector}")),
        }
    }

    async fn status(&mut self) -> Result<String, String> {
        let url = self
            .eval_string("window.location.href")
            .await
            .unwrap_or_default();
        let title = self
            .eval_string("document.title || ''")
            .await
            .unwrap_or_default();
        Ok(format!("URL: {url}\nTitle: {title}"))
    }

    async fn eval_string(&mut self, expr: &str) -> Result<String, String> {
        let result = self
            .send_command(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
            )
            .await?;
        Ok(result
            .get("result")
            .and_then(|r| r.get("value"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string())
    }

    async fn eval_number(&mut self, expr: &str) -> Result<u64, String> {
        let result = self
            .send_command(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
            )
            .await?;
        Ok(result
            .get("result")
            .and_then(|r| r.get("value"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0))
    }

    async fn get_document_node_id(&mut self) -> Result<u64, String> {
        let result = self
            .send_command("DOM.getDocument", json!({ "depth": 0 }))
            .await?;
        result
            .get("root")
            .and_then(|r| r.get("nodeId"))
            .and_then(|n| n.as_u64())
            .ok_or_else(|| "Could not get document node".into())
    }

    fn kill(&mut self) {
        if let Some(ref mut child) = self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn serialize_cdp_value(val: &serde_json::Value) -> String {
    if let Some(v) = val.get("value") {
        match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::Bool(b) => b.to_string(),
            serde_json::Value::Null => "null".to_string(),
            other => other.to_string(),
        }
    } else if let Some(desc) = val.get("description") {
        desc.as_str().unwrap_or("").to_string()
    } else {
        val.to_string()
    }
}

// ─── Browser discovery ───────────────────────────────────────────────────────

fn find_chromium() -> String {
    let candidates = [
        "chromium-browser",
        "chromium",
        "google-chrome",
        "google-chrome-stable",
        "/usr/bin/chromium-browser",
        "/usr/bin/chromium",
        "/usr/bin/google-chrome",
        "/snap/bin/chromium",
    ];
    for c in &candidates {
        if which::which(c).is_ok() {
            return c.to_string();
        }
    }
    "chromium-browser".to_string()
}

// ─── Session management ──────────────────────────────────────────────────────

fn spawn_session() -> Result<mpsc::Sender<CdpCommand>, String> {
    let (tx, mut rx) = mpsc::channel::<CdpCommand>(32);

    std::thread::Builder::new()
        .name("cdp-session".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!("CDP worker: failed to create runtime: {e}");
                    return;
                }
            };

            rt.block_on(async move {
                let mut session: Option<CdpSession> = None;

                while let Some(cmd) = rx.recv().await {
                    // Phase 1: Ensure session exists (before consuming cmd)
                    if session.is_none() {
                        match CdpSession::spawn().await {
                            Ok(s) => {
                                session = Some(s);
                            }
                            Err(e) => {
                                // Consume cmd just to extract the reply sender
                                let reply = match cmd {
                                    CdpCommand::Navigate { reply, .. }
                                    | CdpCommand::Evaluate { reply, .. }
                                    | CdpCommand::Click { reply, .. }
                                    | CdpCommand::Type { reply, .. }
                                    | CdpCommand::Query { reply, .. }
                                    | CdpCommand::Settle { reply, .. }
                                    | CdpCommand::Status { reply, .. }
                                    | CdpCommand::Close { reply, .. } => reply,
                                };
                                let _ = reply.send(Err(e));
                                continue;
                            }
                        }
                    }

                    // Phase 2: Execute the command (session is guaranteed to exist)
                    match cmd {
                        CdpCommand::Navigate { url, reply } => {
                            let r = session.as_mut().unwrap().navigate(&url).await;
                            let _ = reply.send(r);
                        }
                        CdpCommand::Evaluate { expression, reply } => {
                            let r = session.as_mut().unwrap().evaluate(&expression).await;
                            let _ = reply.send(r);
                        }
                        CdpCommand::Click { selector, reply } => {
                            let r = session.as_mut().unwrap().click(&selector).await;
                            let _ = reply.send(r);
                        }
                        CdpCommand::Type { selector, text, reply } => {
                            let r = session.as_mut().unwrap().type_text(&selector, &text).await;
                            let _ = reply.send(r);
                        }
                        CdpCommand::Query { selector, reply } => {
                            let r = session.as_mut().unwrap().query(&selector).await;
                            let _ = reply.send(r);
                        }
                        CdpCommand::Settle { ms, reply } => {
                            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                            let _ = reply.send(Ok(format!("Settled for {ms}ms")));
                        }
                        CdpCommand::Status { reply } => {
                            let r = session.as_mut().unwrap().status().await;
                            let _ = reply.send(r);
                        }
                        CdpCommand::Close { reply } => {
                            if let Some(s) = &mut session {
                                s.kill();
                            }
                            session = None;
                            let _ = reply.send(Ok("Session closed".into()));
                            break;
                        }
                    }
                }

                if let Some(mut s) = session {
                    s.kill();
                }
            });
        })
        .expect("failed to spawn CDP session thread");

    let slot = session_slot();
    let mut guard = slot.lock().unwrap();
    *guard = Some(tx.clone());
    Ok(tx)
}

fn get_sender() -> Result<mpsc::Sender<CdpCommand>, String> {
    let slot = session_slot();
    let guard = slot.lock().unwrap();

    if let Some(tx) = guard.as_ref() {
        Ok(tx.clone())
    } else {
        drop(guard);
        spawn_session()
    }
}

fn reset_session() -> Result<mpsc::Sender<CdpCommand>, String> {
    let slot = session_slot();
    let mut guard = slot.lock().unwrap();
    *guard = None;
    drop(guard);

    std::thread::sleep(std::time::Duration::from_millis(500));

    spawn_session()
}

// ─── Tool input ──────────────────────────────────────────────────────────────

#[derive(serde::Deserialize)]
pub struct BrowserInput {
    /// Action: "navigate" (default), "evaluate", "click", "type", "query", "settle", "status", "close", "reset"
    #[serde(default)]
    pub action: Option<String>,
    /// Target URL (required for "navigate").
    #[serde(default)]
    pub url: Option<String>,
    /// CSS selector (for "click", "type", "query").
    #[serde(default)]
    pub selector: Option<String>,
    /// JS expression (for "evaluate").
    #[serde(default)]
    pub expression: Option<String>,
    /// Text to type (for "type").
    #[serde(default)]
    pub text: Option<String>,
    /// Milliseconds to settle (for "settle", default 2000).
    #[serde(default)]
    pub settle_ms: Option<u64>,
}

// ─── Handler ─────────────────────────────────────────────────────────────────

pub async fn handle(_ctx: &ToolContext, input: &BrowserInput) -> CallToolResult {
    let action = input
        .action
        .as_deref()
        .unwrap_or("navigate")
        .to_lowercase();

    if action == "reset" {
        let slot = session_slot();
        let mut guard = slot.lock().unwrap();
        *guard = None;
        drop(guard);
        return text_result("Session reset. Next command will spawn a new browser.".into());
    }

    let tx = match get_sender() {
        Ok(tx) => tx,
        Err(e) => return error_result(e),
    };

    let (reply, rx) = oneshot::channel();

    let cmd = match action.as_str() {
        "navigate" => {
            let url = match &input.url {
                Some(u) => u.clone(),
                None => return error_result("Action 'navigate' requires a 'url' field".into()),
            };
            if url.trim().is_empty() {
                return error_result("URL must not be empty".into());
            }
            if !url.starts_with("http://") && !url.starts_with("https://") {
                return error_result("URL must start with http:// or https://".into());
            }
            CdpCommand::Navigate { url, reply }
        }
        "evaluate" => {
            let expression = match &input.expression {
                Some(e) => e.clone(),
                None => {
                    return error_result("Action 'evaluate' requires an 'expression' field".into())
                }
            };
            CdpCommand::Evaluate { expression, reply }
        }
        "click" => {
            let selector = match &input.selector {
                Some(s) => s.clone(),
                None => return error_result("Action 'click' requires a 'selector' field".into()),
            };
            CdpCommand::Click { selector, reply }
        }
        "type" => {
            let selector = match &input.selector {
                Some(s) => s.clone(),
                None => return error_result("Action 'type' requires a 'selector' field".into()),
            };
            let text = input.text.clone().unwrap_or_default();
            CdpCommand::Type { selector, text, reply }
        }
        "query" => {
            let selector = match &input.selector {
                Some(s) => s.clone(),
                None => return error_result("Action 'query' requires a 'selector' field".into()),
            };
            CdpCommand::Query { selector, reply }
        }
        "settle" => {
            let ms = input.settle_ms.unwrap_or(2000);
            CdpCommand::Settle { ms, reply }
        }
        "status" => CdpCommand::Status { reply },
        "close" => CdpCommand::Close { reply },
        other => {
            return error_result(format!(
                "Unknown action: {other}. Valid: navigate, evaluate, click, type, query, settle, status, close, reset"
            ))
        }
    };

    let send_result = tx.send(cmd).await;
    if send_result.is_err() {
        tracing::warn!("CDP send failed, attempting recovery");
        let (reply2, rx2) = oneshot::channel();
        let retry_cmd = build_retry_cmd(&action, input, reply2);
        match retry_cmd {
            Some(rc) => {
                let tx2 = match reset_session() {
                    Ok(tx2) => tx2,
                    Err(e) => return error_result(e),
                };
                if let Err(e) = tx2.send(rc).await {
                    return error_result(format!("Recovery failed: {e}"));
                }
                match rx2.await {
                    Ok(Ok(content)) => return text_result(content),
                    Ok(Err(e)) => return error_result(e),
                    Err(_) => return error_result("CDP worker died during recovery".into()),
                }
            }
            None => return error_result("Failed to build recovery command".into()),
        }
    }

    match rx.await {
        Ok(Ok(content)) => text_result(content),
        Ok(Err(e)) => error_result(e),
        Err(_) => error_result(
            "CDP worker died unexpectedly. Use action='reset' to force a new session.".into(),
        ),
    }
}

fn build_retry_cmd(
    action: &str,
    input: &BrowserInput,
    reply: oneshot::Sender<Result<String, String>>,
) -> Option<CdpCommand> {
    match action {
        "navigate" => {
            let url = input.url.as_ref()?;
            Some(CdpCommand::Navigate { url: url.clone(), reply })
        }
        "evaluate" => {
            let expression = input.expression.as_ref()?;
            Some(CdpCommand::Evaluate { expression: expression.clone(), reply })
        }
        "click" => {
            let selector = input.selector.as_ref()?;
            Some(CdpCommand::Click { selector: selector.clone(), reply })
        }
        "type" => {
            let selector = input.selector.as_ref()?;
            let text = input.text.clone().unwrap_or_default();
            Some(CdpCommand::Type { selector: selector.clone(), text, reply })
        }
        "query" => {
            let selector = input.selector.as_ref()?;
            Some(CdpCommand::Query { selector: selector.clone(), reply })
        }
        "settle" => {
            let ms = input.settle_ms.unwrap_or(2000);
            Some(CdpCommand::Settle { ms, reply })
        }
        "status" => Some(CdpCommand::Status { reply }),
        _ => None,
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_navigate_requires_url() {
        let ctx = ToolContext::new("nobodys_mcp".into(), "0.1.0".into());
        let input = BrowserInput {
            action: Some("navigate".into()),
            url: None,
            selector: None,
            expression: None,
            text: None,
            settle_ms: None,
        };
        let result = handle(&ctx, &input).await;
        assert!(result.is_error.unwrap());
    }

    #[tokio::test]
    async fn test_evaluate_requires_expression() {
        let ctx = ToolContext::new("nobodys_mcp".into(), "0.1.0".into());
        let input = BrowserInput {
            action: Some("evaluate".into()),
            url: None,
            selector: None,
            expression: None,
            text: None,
            settle_ms: None,
        };
        let result = handle(&ctx, &input).await;
        assert!(result.is_error.unwrap());
    }

    #[tokio::test]
    async fn test_click_requires_selector() {
        let ctx = ToolContext::new("nobodys_mcp".into(), "0.1.0".into());
        let input = BrowserInput {
            action: Some("click".into()),
            url: None,
            selector: None,
            expression: None,
            text: None,
            settle_ms: None,
        };
        let result = handle(&ctx, &input).await;
        assert!(result.is_error.unwrap());
    }

    #[tokio::test]
    async fn test_invalid_url_scheme() {
        let ctx = ToolContext::new("nobodys_mcp".into(), "0.1.0".into());
        let input = BrowserInput {
            action: Some("navigate".into()),
            url: Some("ftp://example.com".into()),
            selector: None,
            expression: None,
            text: None,
            settle_ms: None,
        };
        let result = handle(&ctx, &input).await;
        assert!(result.is_error.unwrap());
    }

    #[tokio::test]
    async fn test_unknown_action() {
        let ctx = ToolContext::new("nobodys_mcp".into(), "0.1.0".into());
        let input = BrowserInput {
            action: Some("fly".into()),
            url: None,
            selector: None,
            expression: None,
            text: None,
            settle_ms: None,
        };
        let result = handle(&ctx, &input).await;
        assert!(result.is_error.unwrap());
    }
}
