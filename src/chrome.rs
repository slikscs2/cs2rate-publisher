use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    time::sleep,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

pub fn executable() -> Result<(PathBuf, &'static str)> {
    let roots = ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    for (name, relative) in [
        ("chrome", "Google/Chrome/Application/chrome.exe"),
        ("msedge", "Microsoft/Edge/Application/msedge.exe"),
    ] {
        if let Some(path) = roots
            .iter()
            .map(|root| root.join(relative))
            .find(|path| path.is_file())
        {
            return Ok((path, name));
        }
    }
    bail!("Установите Google Chrome или Microsoft Edge.")
}

pub fn launch(profile: &Path, args: &[&str]) -> Result<Child> {
    let (binary, _) = executable()?;
    Ok(Command::new(binary)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-mode",
        ])
        .args(args)
        .kill_on_drop(true)
        .spawn()?)
}

pub fn launch_detached(profile: &Path, args: &[&str]) -> Result<()> {
    let (binary, _) = executable()?;
    std::process::Command::new(binary)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-mode",
        ])
        .args(args)
        .spawn()?;
    Ok(())
}

pub struct Cdp {
    child: Child,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
}

impl Cdp {
    pub async fn open(profile: &Path) -> Result<Self> {
        let port_file = profile.join("DevToolsActivePort");
        let old = std::fs::read(&port_file).ok();
        let mut child = launch(
            profile,
            &[
                "--headless=new",
                "--remote-debugging-port=0",
                "--remote-debugging-address=127.0.0.1",
                "about:blank",
            ],
        )?;
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()?;
        for _ in 0..100 {
            ensure!(
                child.try_wait()?.is_none(),
                "Браузер Facebook уже открыт или завершился при запуске."
            );
            if let Ok(content) = std::fs::read(&port_file) {
                if old.as_ref() != Some(&content) {
                    if let Some(port) = String::from_utf8_lossy(&content)
                        .lines()
                        .next()
                        .and_then(|s| s.parse::<u16>().ok())
                    {
                        if let Ok(response) = http
                            .get(format!("http://127.0.0.1:{port}/json/list"))
                            .send()
                            .await
                        {
                            let pages: Vec<Value> = response.json().await?;
                            if let Some(socket) = pages
                                .iter()
                                .find(|p| p["type"] == "page")
                                .and_then(|p| p["webSocketDebuggerUrl"].as_str())
                            {
                                ensure!(
                                    socket.starts_with(&format!("ws://127.0.0.1:{port}/")),
                                    "Неожиданный адрес браузера."
                                );
                                let (socket, _) = connect_async(socket).await?;
                                return Ok(Self {
                                    child,
                                    socket,
                                    next_id: 0,
                                });
                            }
                        }
                    }
                }
            }
            sleep(Duration::from_millis(100)).await;
        }
        bail!("Браузер Facebook не запустился.")
    }

    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        self.socket
            .send(Message::Text(
                json!({"id":id,"method":method,"params":params})
                    .to_string()
                    .into(),
            ))
            .await?;
        tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(frame) = self.socket.next().await {
                let frame = frame?;
                if !frame.is_text() {
                    continue;
                }
                let reply: Value = serde_json::from_str(frame.to_text()?)?;
                if reply["id"].as_u64() == Some(id) {
                    ensure!(
                        reply.get("error").is_none(),
                        "Ошибка браузера {method}: {}",
                        reply["error"]
                    );
                    return Ok(reply["result"].clone());
                }
            }
            bail!("Окно браузера было закрыто.")
        })
        .await
        .context("Браузер долго отвечает")?
    }

    pub async fn eval(&mut self, expression: &str) -> Result<Value> {
        let reply = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expression, "returnByValue": true, "awaitPromise": true
                }),
            )
            .await?;
        ensure!(
            reply.get("exceptionDetails").is_none(),
            "Не удалось прочитать страницу Facebook."
        );
        Ok(reply["result"]["value"].clone())
    }

    pub async fn close(mut self) {
        let _ = self.call("Browser.close", json!({})).await;
        let _ = tokio::time::timeout(Duration::from_secs(4), self.child.wait()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires installed Chrome or Edge"]
    async fn chromium_profile_can_reopen_after_closing() {
        let profile = tempfile::tempdir().unwrap();
        for _ in 0..2 {
            let mut page = Cdp::open(profile.path()).await.unwrap();
            assert_eq!(page.eval("location.href").await.unwrap(), "about:blank");
            page.close().await;
        }
    }
}
