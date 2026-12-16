use crate::{App, Settings, settings::entries};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use grammers_client::{
    Client, InvocationError, SenderPool, SignInError, client::PasswordToken, media::InputMedia,
    message::InputMessage, tl,
};
use grammers_session::{Session, storages::SqliteSession, types::PeerRef, updates::UpdatesLike};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct Connection {
    client: Client,
    session: Arc<SqliteSession>,
    updates: mpsc::Receiver<UpdatesLike>,
    handle: grammers_client::sender::SenderPoolFatHandle,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.handle.quit();
    }
}

async fn connect(app: &App, config: &Settings) -> Result<Connection> {
    let path = app.root.join("telegram-rust.sqlite3");
    let session = Arc::new(SqliteSession::open(path).await?);
    let pool = SenderPool::new(session.clone(), config.api_id()?);
    let client = Client::new(pool.handle.clone());
    tokio::spawn(pool.runner.run());
    Ok(Connection {
        client,
        session,
        updates: pool.updates,
        handle: pool.handle,
    })
}

pub async fn login(
    app: &App,
    config: &Settings,
    by_phone: bool,
    cancel: &CancellationToken,
) -> Result<()> {
    let result = tokio::select! {
        _ = cancel.cancelled() => return Ok(()),
        result = authenticate(app, config, by_phone, cancel) => result
    };
    result?;
    app.emit(
        "Вход в Telegram выполнен. Можно запускать расписание.",
        "success",
    );
    Ok(())
}

async fn authenticate(
    app: &App,
    config: &Settings,
    by_phone: bool,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut connection = connect(app, config).await?;
    if connection.client.is_authorized().await? {
        return Ok(());
    }
    if by_phone {
        let phone = app
            .ask(
                "Введите номер Telegram в международном формате, например +79991234567.",
                false,
                cancel,
            )
            .await?;
        let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
        ensure!(
            phone.starts_with('+')
                && (7..=15).contains(&digits.len())
                && phone
                    .chars()
                    .all(|c| c.is_ascii_digit() || "+ ()-".contains(c)),
            "Проверьте номер. Укажите + и код страны."
        );
        let token = connection
            .client
            .request_login_code(&format!("+{digits}"), config.hash.trim())
            .await
            .context("Telegram не отправил код")?;
        for _ in 0..3 {
            let code = app
                .ask(
                    "Введите код из служебного чата Telegram или SMS.",
                    false,
                    cancel,
                )
                .await?;
            ensure!(!code.is_empty(), "Вход отменён.");
            let code = code.replace([' ', '-'], "");
            match connection.client.sign_in(&token, &code).await {
                Ok(_) => return Ok(()),
                Err(SignInError::PasswordRequired(token)) => {
                    return password(app, &connection.client, token, cancel).await;
                }
                Err(SignInError::InvalidCode) => app.emit("Код Telegram не подошёл.", "error"),
                Err(error) => return Err(error.into()),
            }
        }
        bail!("Запустите вход снова и запросите новый код.");
    }
    qr_login(app, config, &mut connection, cancel).await
}

async fn password(
    app: &App,
    client: &Client,
    token: PasswordToken,
    cancel: &CancellationToken,
) -> Result<()> {
    app.state().qr = serde_json::Value::Null;
    let password = app
        .ask(
            "Введите пароль двухэтапной проверки Telegram.",
            true,
            cancel,
        )
        .await?;
    ensure!(!password.is_empty(), "Вход отменён.");
    client.check_password(token, password.as_bytes()).await?;
    Ok(())
}

fn is_login_update(update: UpdatesLike) -> bool {
    use tl::enums::{Update, Updates};
    let UpdatesLike::Updates(update) = update else {
        return false;
    };
    match update {
        Updates::UpdateShort(update) => matches!(update.update, Update::LoginToken),
        Updates::Updates(updates) => updates
            .updates
            .iter()
            .any(|u| matches!(u, Update::LoginToken)),
        Updates::Combined(updates) => updates
            .updates
            .iter()
            .any(|u| matches!(u, Update::LoginToken)),
        _ => false,
    }
}

async fn qr_login(
    app: &App,
    config: &Settings,
    connection: &mut Connection,
    cancel: &CancellationToken,
) -> Result<()> {
    use tl::enums::auth::LoginToken;
    use tl::functions::auth::{ExportLoginToken, ImportLoginToken};
    let request = ExportLoginToken {
        api_id: config.api_id()?,
        api_hash: config.hash.trim().to_owned(),
        except_ids: vec![],
    };
    let client = &connection.client;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    let mut result = client.invoke(&request).await;
    loop {
        match result {
            Ok(LoginToken::Token(token)) => {
                let uri = format!("tg://login?token={}", URL_SAFE_NO_PAD.encode(token.token));
                let code = qrcode::QrCode::new(uri.as_bytes())?;
                let width = code.width() + 8;
                let mut matrix = vec![vec![false; width]; width];
                for y in 0..code.width() {
                    for x in 0..code.width() {
                        matrix[y + 4][x + 4] = code[(x, y)] == qrcode::Color::Dark;
                    }
                }
                app.state().qr = serde_json::to_value(matrix)?;
                let valid =
                    (i64::from(token.expires) - chrono::Utc::now().timestamp()).clamp(1, 60) as u64;
                let refresh =
                    (tokio::time::Instant::now() + Duration::from_secs(valid)).min(deadline);
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => return Ok(()),
                        _ = tokio::time::sleep_until(refresh) => break,
                        update = connection.updates.recv() => {
                            if is_login_update(update.context("Соединение с Telegram закрыто.")?) { break; }
                        }
                    }
                }
                ensure!(
                    tokio::time::Instant::now() < deadline,
                    "Время входа по QR-коду истекло."
                );
                result = client.invoke(&request).await;
            }
            Ok(LoginToken::MigrateTo(token)) => {
                connection.session.set_home_dc_id(token.dc_id).await?;
                result = client
                    .invoke_in_dc(token.dc_id, &ImportLoginToken { token: token.token })
                    .await;
            }
            Ok(LoginToken::Success(_)) => {
                ensure!(
                    client.is_authorized().await?,
                    "Telegram не подтвердил вход."
                );
                return Ok(());
            }
            Err(error) if error.is("SESSION_PASSWORD_NEEDED") => {
                let tl::enums::account::Password::Password(info) = client
                    .invoke(&tl::functions::account::GetPassword {})
                    .await?;
                return password(app, client, PasswordToken::new(info), cancel).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

async fn resolve(client: &Client, target: &str) -> Result<PeerRef> {
    if let Ok(number) = target.parse::<i64>() {
        let mut dialogs = client.iter_dialogs();
        while let Some(dialog) = dialogs.next().await? {
            if dialog.peer().id().bot_api_dialog_id() == Some(number) {
                return dialog
                    .peer()
                    .to_ref()
                    .await
                    .map_err(|error| anyhow!("{error}"))?
                    .context("Чат недоступен.");
            }
        }
        bail!("Чат с таким ID отсутствует в списке диалогов.");
    }
    let username = target
        .strip_prefix("https://t.me/")
        .or_else(|| target.strip_prefix("https://telegram.me/"))
        .unwrap_or(target)
        .trim_start_matches('@')
        .trim_end_matches('/');
    ensure!(
        !username.is_empty()
            && username
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
        "Укажите имя чата, публичную ссылку t.me или ID."
    );
    let peer = client
        .resolve_username(username)
        .await?
        .context("Telegram не нашёл этот чат.")?;
    peer.to_ref()
        .await
        .map_err(|error| anyhow!("{error}"))?
        .context("Чат недоступен.")
}

async fn send(client: &Client, config: &Settings, peer: PeerRef) -> Result<()> {
    let message = config.message();
    if config.images.is_empty() {
        client
            .send_message(peer, InputMessage::new().text(message))
            .await?;
        return Ok(());
    }
    let mut uploaded = Vec::new();
    for path in &config.images {
        uploaded.push(client.upload_file(path).await?);
    }
    if uploaded.len() == 1 {
        client
            .send_message(
                peer,
                InputMessage::new().text(message).photo(uploaded.remove(0)),
            )
            .await?;
        return Ok(());
    }
    for (index, chunk) in uploaded.chunks(10).enumerate() {
        let caption = if index == 0 { message.as_str() } else { "" };
        if let [file] = chunk {
            client
                .send_message(peer, InputMessage::new().text(caption).photo(file.clone()))
                .await?;
            continue;
        }
        let mut album = Vec::new();
        for (index, file) in chunk.iter().enumerate() {
            album.push(
                InputMedia::new()
                    .photo(file.clone())
                    .caption(if index == 0 { caption } else { "" }),
            );
        }
        client.send_album(peer, album).await?;
    }
    Ok(())
}

pub async fn publish(
    app: &App,
    config: &Settings,
    cancel: &CancellationToken,
) -> Result<Option<Duration>> {
    tokio::select! {
        _ = cancel.cancelled() => Ok(None),
        result = publish_inner(app, config) => result,
    }
}

async fn publish_inner(app: &App, config: &Settings) -> Result<Option<Duration>> {
    let connection = async {
        let connection = connect(app, config).await?;
        ensure!(
            connection.client.is_authorized().await?,
            "Войдите в Telegram по номеру или QR-коду."
        );
        Ok::<_, anyhow::Error>(connection)
    }
    .await;
    let connection = match connection {
        Ok(connection) => connection,
        Err(error) => {
            for target in entries(&config.telegram) {
                app.delivery(
                    "Telegram",
                    target,
                    "failed",
                    &format!("{error:#}"),
                    Some(config),
                );
            }
            return Err(error);
        }
    };
    let client = &connection.client;
    for target in entries(&config.telegram) {
        let peer = match resolve(client, target).await {
            Ok(peer) => peer,
            Err(error) => {
                app.delivery(
                    "Telegram",
                    target,
                    "failed",
                    &format!("{error:#}"),
                    Some(config),
                );
                app.emit(format!("Telegram · {target}: {error:#}"), "error");
                if let Some(wait) = telegram_wait(app, &error) {
                    return Ok(Some(wait));
                }
                continue;
            }
        };
        app.delivery(
            "Telegram",
            target,
            "unknown",
            "Начата отправка сообщения.",
            None,
        );
        let result = send(client, config, peer).await;
        match result {
            Ok(()) => {
                app.delivery("Telegram", target, "published", "", None);
                app.emit(format!("Публикация в Telegram: {target}"), "success");
            }
            Err(error) => {
                app.delivery("Telegram", target, "unknown", &format!("{error:#}"), None);
                if let Some(wait) = telegram_wait(app, &error) {
                    return Ok(Some(wait));
                }
                app.emit(format!("Telegram · {target}: {error:#}"), "error");
            }
        }
    }
    Ok(None)
}

fn telegram_wait(app: &App, error: &anyhow::Error) -> Option<Duration> {
    let InvocationError::Rpc(rpc) = error.downcast_ref::<InvocationError>()? else {
        return None;
    };
    if !rpc.is("FLOOD_WAIT") && !rpc.is("SLOWMODE_WAIT") && !rpc.is("FLOOD_PREMIUM_WAIT") {
        return None;
    }
    let seconds = rpc
        .value
        .and_then(|value| u64::try_from(value).ok())
        .unwrap_or(60);
    app.emit(
        format!("Telegram запросил паузу {seconds} с, отправка в этот цикл остановлена."),
        "error",
    );
    Some(Duration::from_secs(seconds))
}
