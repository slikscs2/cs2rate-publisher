#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod calendar;
mod campaigns;
mod chrome;
mod chrome_pipe;
mod facebook;
mod history;
mod self_update;
mod settings;
mod steam;
mod telegram;
mod updates;

use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    extract::{Path as ExtractPath, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{Local, NaiveTime, TimeDelta};
use serde::Deserialize;
use serde_json::{Value, json};
use settings::Settings;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, oneshot};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct App {
    root: Arc<PathBuf>,
    origin: Arc<str>,
    inner: Arc<Mutex<Workspace>>,
    isolated: bool,
    shutdown: CancellationToken,
}

struct Workspace {
    config: Settings,
    images_revision: u64,
    logs: VecDeque<Value>,
    job: Option<CancellationToken>,
    verify: Option<Arc<Notify>>,
    selecting: bool,
    waiting: Option<(Instant, Instant)>,
    publishing: bool,
    status: String,
    notice: Value,
    qr: Value,
    prompt: Option<(String, String, bool, oneshot::Sender<String>)>,
    pending: usize,
    steam_profiles: Value,
    steam_drafts: Value,
    update: Option<updates::Update>,
    updating: bool,
    update_ready: Option<PathBuf>,
    campaigns: Vec<campaigns::Campaign>,
    editor_revision: u64,
    deliveries: Vec<Value>,
}

impl App {
    fn state(&self) -> MutexGuard<'_, Workspace> {
        self.inner.lock().expect("workspace lock")
    }

    fn emit(&self, text: impl Into<String>, kind: &str) {
        let text = text.into();
        let publication_event = ["Steam ·", "Telegram", "Публикация в Telegram", "Facebook"]
            .iter()
            .any(|prefix| text.starts_with(prefix));
        let now = Local::now();
        let time = if publication_event {
            now.format("%d.%m %H:%M:%S").to_string()
        } else {
            now.format("%H:%M:%S").to_string()
        };
        if publication_event {
            if let Err(error) = history::write(&self.root, &time, &text, kind) {
                eprintln!("Не удалось сохранить событие публикации: {error:#}");
            }
        }
        let mut state = self.state();
        if state.logs.len() >= 250 {
            state.logs.pop_front();
        }
        state.logs.push_back(json!({
            "time": time, "message": text, "kind": kind
        }));
    }

    fn fail(&self, error: impl std::fmt::Display) {
        let message = error.to_string();
        self.emit(&message, "error");
        self.notify(message);
    }

    fn notify(&self, message: String) {
        self.state().notice = json!({"id": uuid::Uuid::new_v4().to_string(), "message": message});
    }

    fn refresh_pending(&self) {
        match facebook::pending(&self.root) {
            Ok(pending) => self.state().pending = pending,
            Err(error) => self.emit(format!("Журнал Facebook: {error:#}"), "error"),
        }
    }

    fn profile(&self) -> Result<PathBuf> {
        let (_, browser) = chrome::executable()?;
        Ok(self.root.join("facebook-browser").join(browser))
    }

    fn refresh_steam(&self) -> Result<()> {
        let profiles = serde_json::to_value(steam::profiles(&self.root)?)?;
        let drafts = serde_json::to_value(steam::drafts(&self.root)?)?;
        let mut state = self.state();
        state.steam_profiles = profiles;
        state.steam_drafts = drafts;
        Ok(())
    }

    fn save(&self, config: Settings) -> Result<()> {
        config.save(&self.root, !self.isolated)?;
        self.state().config = config;
        Ok(())
    }

    fn delivery(
        &self,
        platform: &str,
        target: &str,
        status: &str,
        detail: &str,
        retry: Option<&Settings>,
    ) {
        let result =
            history::record(&self.root, platform, target, status, detail, retry).and_then(|_| {
                let mut state = self.state();
                state.deliveries = history::deliveries(&self.root)?;
                Ok(())
            });
        if let Err(error) = result {
            self.emit(format!("Журнал групп · {error:#}"), "error");
        }
    }

    fn form(&self, form: Option<Settings>) -> Result<Settings> {
        let mut config = form.context("Настройки не получены.")?;
        config.images = self.state().config.images.clone();
        Ok(config)
    }

    fn begin(&self, label: &str) -> Result<CancellationToken> {
        let mut state = self.state();
        ensure!(state.job.is_none(), "Сначала остановите текущую операцию.");
        let token = CancellationToken::new();
        state.job = Some(token.clone());
        state.status = label.into();
        Ok(token)
    }

    fn finish(&self) {
        let mut state = self.state();
        state.job = None;
        state.verify = None;
        state.waiting = None;
        state.publishing = false;
        state.updating = false;
        state.qr = Value::Null;
        state.prompt = None;
        state.status = "Готово к настройке".into();
    }

    async fn ask(&self, text: &str, masked: bool, cancel: &CancellationToken) -> Result<String> {
        let (sender, receiver) = oneshot::channel();
        self.state().prompt = Some((
            uuid::Uuid::new_v4().to_string(),
            text.into(),
            masked,
            sender,
        ));
        tokio::select! {
            _ = cancel.cancelled() => bail!("Вход отменён."),
            answer = receiver => {
                let answer = answer?;
                Ok(if masked { answer } else { answer.trim().to_owned() })
            }
        }
    }
}

#[derive(Deserialize)]
struct Action {
    action: String,
    form: Option<Settings>,
    index: Option<usize>,
    revision: Option<u64>,
    by_phone: Option<bool>,
    id: Option<String>,
    value: Option<String>,
    profile: Option<uuid::Uuid>,
    label: Option<String>,
    confirmed: Option<bool>,
    draft: Option<i64>,
    url: Option<String>,
    targets: Option<Vec<steam::Target>>,
    body: Option<String>,
    campaign: Option<uuid::Uuid>,
    campaign_name: Option<String>,
    delivery: Option<String>,
}

fn app_header(headers: &HeaderMap) -> bool {
    headers
        .get("x-desktop-ui")
        .and_then(|value| value.to_str().ok())
        == Some("1")
}

async fn read_state(State(app): State<App>, headers: HeaderMap) -> Response {
    if !app_header(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut state = app.state();
    if let Some(marker) = state.update_ready.take() {
        self_update::signal_ready(marker);
    }
    let (progress, countdown) = state
        .waiting
        .map(|(start, end)| {
            let seconds = end.saturating_duration_since(Instant::now()).as_secs();
            let denominator = (end - start).as_secs_f64().max(1.0);
            let fraction =
                1.0 - end.saturating_duration_since(Instant::now()).as_secs_f64() / denominator;
            (
                fraction.clamp(0.0, 1.0),
                format!(
                    "{:02}:{:02}:{:02}",
                    seconds / 3600,
                    seconds / 60 % 60,
                    seconds % 60
                ),
            )
        })
        .unwrap_or_default();
    let phase = if state.publishing {
        "publishing"
    } else if state.waiting.is_some() {
        "waiting"
    } else {
        "idle"
    };
    let mut config = serde_json::to_value(&state.config).expect("settings serialize");
    config
        .as_object_mut()
        .expect("settings object")
        .remove("images");
    Json(json!({
        "settings": config, "image_revision": state.images_revision,
        "images": state.config.images.iter().map(|path| path.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>(),
        "status": state.status, "phase": phase, "progress": progress, "countdown": countdown,
        "motion": true, "logs": state.logs, "notice": state.notice, "feedback": "",
        "busy": state.job.is_some(), "publishing": state.publishing, "pending": state.pending,
        "steam_profiles": state.steam_profiles, "steam_drafts": state.steam_drafts,
        "version": updates::CURRENT_VERSION,
        "update_version": state.update.as_ref().map(|update| update.version.to_string()),
        "updating": state.updating,
        "campaigns": state.campaigns.iter().map(|campaign| json!({"id":campaign.id,"name":campaign.name})).collect::<Vec<_>>(),
        "editor_revision": state.editor_revision,
        "deliveries": state.deliveries,
        "can_verify": state.job.is_none() || state.verify.is_some(),
        "qr": state.qr, "prompt": state.prompt.as_ref().map(|(id, text, masked, _)| (id, text, masked))
    })).into_response()
}

async fn handle(
    State(app): State<App>,
    headers: HeaderMap,
    Json(action): Json<Action>,
) -> StatusCode {
    if !app_header(&headers)
        || headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(&app.origin)
    {
        return StatusCode::FORBIDDEN;
    }
    let result = if action.action == "steam_open_all" {
        let worker = app.clone();
        tokio::task::spawn_blocking(move || dispatch(&worker, action))
            .await
            .unwrap_or_else(|error| Err(error.into()))
    } else {
        dispatch(&app, action)
    };
    if let Err(error) = result {
        app.fail(format!("{error:#}"));
    }
    StatusCode::NO_CONTENT
}

fn dispatch(app: &App, request: Action) -> Result<()> {
    match request.action.as_str() {
        "steam_add" => steam::add(
            app,
            request.label.as_deref().unwrap_or_default(),
            request.confirmed == Some(true),
        )?,
        "steam_signin" | "steam_open_account" => steam::open_profile(
            app,
            request.profile.context("Выберите профиль Steam.")?,
            request.action == "steam_signin",
        )?,
        "steam_open_group" => steam::open_group(
            app,
            request.profile.context("Выберите профиль Steam.")?,
            request.url.as_deref().context("Укажите группу Steam.")?,
        )?,
        "steam_open_all" => {
            let body = request.body.as_deref().unwrap_or_default().trim();
            ensure!(
                !body.is_empty() && body.chars().count() <= 16_000,
                "Добавьте текст объявления до 16 000 символов."
            );
            let count = steam::open_all(app, request.targets.as_deref().unwrap_or_default(), body)?;
            app.notify(format!(
                "Заполнено форм Steam: {count}. Проверьте текст и опубликуйте в Steam."
            ));
        }
        "steam_remove" => {
            ensure!(
                !app.state()
                    .config
                    .steam_targets
                    .iter()
                    .any(|target| Some(target.profile) == request.profile),
                "Сначала уберите группы этого профиля на главной и сохраните настройки."
            );
            steam::remove(app, request.profile.context("Выберите профиль Steam.")?)?;
        }
        "steam_open_draft" => steam::open_draft(app, request.draft.context("Выберите черновик.")?)?,
        "steam_close_draft" => {
            steam::close_draft(app, request.draft.context("Выберите черновик.")?)?
        }
        "about_site" => {
            std::process::Command::new("explorer.exe")
                .arg("https://cs2rate.pro/")
                .spawn()?;
        }
        "download_update" => {
            let url = app
                .state()
                .update
                .as_ref()
                .map(|update| update.download_url.clone())
                .context("Обновление пока недоступно.")?;
            std::process::Command::new("explorer.exe")
                .arg(url)
                .spawn()?;
        }
        "install_update" => {
            let update = app
                .state()
                .update
                .clone()
                .context("Обновление пока недоступно.")?;
            let draft = app.form(request.form)?;
            let cancel = app.begin("Загрузка обновления…")?;
            app.state().updating = true;
            let app = app.clone();
            tokio::spawn(async move {
                let prepared = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        app.finish();
                        return;
                    }
                    prepared = self_update::prepare(&update) => prepared,
                };
                let result = prepared.and_then(|prepared| {
                    ensure!(!cancel.is_cancelled(), "Обновление отменено.");
                    app.save(draft)?;
                    prepared.handoff()
                });
                match result {
                    Ok(()) => app.shutdown.cancel(),
                    Err(error) => {
                        if !cancel.is_cancelled() {
                            app.fail(format!("Не удалось обновить приложение. {error:#}"));
                        }
                        app.finish();
                    }
                }
            });
        }
        "campaign_save" => {
            let name = campaigns::name(request.campaign_name.as_deref().unwrap_or_default())?;
            let draft = campaigns::clean(app.form(request.form)?);
            let mut state = app.state();
            ensure!(!state.selecting, "Дождитесь закрытия окна выбора файла.");
            let mut list = state.campaigns.clone();
            if let Some(id) = request.campaign {
                let item = list
                    .iter_mut()
                    .find(|item| item.id == id)
                    .context("Кампания не найдена.")?;
                item.name = name;
                item.draft = draft;
            } else {
                list.push(campaigns::Campaign {
                    id: uuid::Uuid::new_v4(),
                    name,
                    draft,
                });
            }
            campaigns::save(&app.root, &list)?;
            state.campaigns = list;
            drop(state);
            app.notify("Кампания сохранена.".into());
        }
        "campaign_load" => {
            let id = request.campaign.context("Выберите кампанию.")?;
            let current = app.form(request.form)?;
            let mut draft = {
                let state = app.state();
                ensure!(
                    state.job.is_none() && !state.selecting,
                    "Остановите текущий цикл и закройте окно выбора файла."
                );
                state
                    .campaigns
                    .iter()
                    .find(|item| item.id == id)
                    .context("Кампания не найдена.")?
                    .draft
                    .clone()
            };
            draft.api = current.api;
            draft.hash = current.hash;
            draft.startup = current.startup;
            app.save(draft)?;
            let mut state = app.state();
            state.images_revision += 1;
            state.editor_revision += 1;
        }
        "campaign_delete" => {
            let id = request.campaign.context("Выберите кампанию.")?;
            let mut state = app.state();
            ensure!(!state.selecting, "Дождитесь закрытия окна выбора файла.");
            let mut list = state.campaigns.clone();
            list.retain(|item| item.id != id);
            campaigns::save(&app.root, &list)?;
            state.campaigns = list;
        }
        "campaign_export" | "campaign_import" => {
            let mut state = app.state();
            ensure!(!state.selecting, "Дождитесь закрытия окна выбора файла.");
            let export = request.action == "campaign_export";
            let list = state.campaigns.clone();
            ensure!(
                !export || !list.is_empty(),
                "Сначала сохраните хотя бы одну кампанию."
            );
            state.selecting = true;
            drop(state);
            let app = app.clone();
            let root = app.root.clone();
            tokio::spawn(async move {
                let task = tokio::task::spawn_blocking(
                    move || -> Result<Option<Vec<campaigns::Campaign>>> {
                        let picker = rfd::FileDialog::new()
                            .add_filter("Кампании CS2RATE Publisher", &["json"]);
                        if export {
                            if let Some(path) =
                                picker.set_file_name("CS2RATE-campaigns.json").save_file()
                            {
                                campaigns::export(&path, list)?;
                                return Ok(Some(Vec::new()));
                            }
                        } else if let Some(path) = picker.pick_file() {
                            return Ok(Some(campaigns::import(&root, &path)?));
                        }
                        Ok(None)
                    },
                )
                .await;
                let task = {
                    let mut state = app.state();
                    state.selecting = false;
                    match task {
                        Ok(Ok(Some(list))) if !export => {
                            state.campaigns = list;
                            Ok(Ok(Some(Vec::new())))
                        }
                        result => result,
                    }
                };
                match task {
                    Ok(Ok(Some(_))) if export => app.notify("Резервная копия сохранена.".into()),
                    Ok(Ok(Some(_))) => app.notify("Кампании добавлены из резервной копии.".into()),
                    Ok(Ok(None)) => (),
                    Ok(Err(error)) => app.fail(format!("Резервная копия · {error:#}")),
                    Err(error) => app.fail(error),
                }
            });
        }
        "retry_delivery" => {
            let id = request.delivery.as_deref().context("Выберите отправку.")?;
            let current = app.form(request.form)?;
            let (platform, target, mut draft) = history::retry(&app.root, id)?;
            draft.api = current.api;
            draft.hash = current.hash;
            draft.approved = current.approved;
            draft.telegram_enabled = platform == "Telegram";
            draft.facebook_enabled = platform == "Facebook";
            draft.steam_enabled = false;
            if draft.telegram_enabled {
                draft.telegram = target.clone();
            }
            if draft.facebook_enabled {
                draft.facebook = target.clone();
            }
            draft.validate()?;
            let cancel = app.begin("Повтор отправки…")?;
            let app = app.clone();
            tokio::spawn(async move {
                let result = if draft.telegram_enabled {
                    telegram::publish(&app, &draft, &cancel).await.map(|_| ())
                } else {
                    facebook::run(&app, &draft, false, &cancel).await
                };
                if let Err(error) = result {
                    app.fail(format!("{error:#}"));
                }
                app.refresh_pending();
                app.finish();
            });
        }
        "save" => {
            app.save(app.form(request.form)?)?;
            app.emit("Настройки сохранены.", "success");
        }
        "choose" => {
            let mut state = app.state();
            if state.selecting {
                return Ok(());
            }
            state.selecting = true;
            drop(state);
            let app = app.clone();
            tokio::spawn(async move {
                let paths = tokio::task::spawn_blocking(|| {
                    rfd::FileDialog::new()
                        .set_title("Выберите скриншоты")
                        .add_filter("Изображения", &["png", "jpg", "jpeg"])
                        .pick_files()
                })
                .await;
                let mut state = app.state();
                state.selecting = false;
                if let Ok(Some(paths)) = paths {
                    let before = state.config.images.len();
                    for path in paths {
                        if !state.config.images.contains(&path) {
                            state.config.images.push(path);
                        }
                    }
                    if state.config.images.len() != before {
                        state.images_revision += 1;
                    }
                }
            });
        }
        "clear" | "remove" => {
            let mut state = app.state();
            if request.action == "clear" {
                state.config.images.clear();
            } else if let Some(index) = request.index {
                if request.revision != Some(state.images_revision)
                    || index >= state.config.images.len()
                {
                    return Ok(());
                }
                state.config.images.remove(index);
            }
            state.images_revision += 1;
        }
        "answer" => {
            let mut state = app.state();
            if state
                .prompt
                .as_ref()
                .is_some_and(|p| Some(&p.0) == request.id.as_ref())
            {
                if let Some((_, _, _, sender)) = state.prompt.take() {
                    let _ = sender.send(request.value.unwrap_or_default());
                }
            }
        }
        "stop" => {
            let mut state = app.state();
            if let Some(job) = &state.job {
                job.cancel();
                state.status = "Остановка…".into();
            }
        }
        "start" => {
            let config = app.form(request.form)?;
            let (minutes, first) = config.validate()?;
            let window = calendar::Window::parse(&config)?;
            if config.steam_enabled {
                let profiles = app.state().steam_profiles.clone();
                for target in &config.steam_targets {
                    ensure!(
                        profiles.as_array().is_some_and(|items| items
                            .iter()
                            .any(|item| item["id"].as_str().and_then(|id| id.parse().ok())
                                == Some(target.profile))),
                        "Выберите существующий профиль для каждой группы Steam."
                    );
                }
            }
            let cancel = app.begin("Расписание запущено")?;
            let verify = Arc::new(Notify::new());
            if let Err(error) = app.save(config.clone()) {
                app.finish();
                return Err(error);
            }
            if config.facebook_enabled && !config.facebook.trim().is_empty() {
                app.state().verify = Some(verify.clone());
            }
            let app = app.clone();
            tokio::spawn(async move {
                if let Err(error) =
                    schedule(&app, config, minutes, first, &window, &cancel, &verify).await
                {
                    app.fail(format!("{error:#}"));
                }
                app.finish();
            });
        }
        "telegram" | "facebook" | "verify" => {
            if request.action == "verify" {
                if let Some(verify) = app.state().verify.clone() {
                    verify.notify_one();
                    return Ok(());
                }
            }
            let config = if request.action == "facebook" {
                None
            } else {
                Some(app.form(request.form)?)
            };
            if request.action == "telegram" {
                config.as_ref().expect("telegram settings").api_id()?;
            }
            if request.action == "verify" {
                let config = config.as_ref().expect("verification settings");
                ensure!(
                    config.facebook_enabled && !config.facebook.trim().is_empty(),
                    "Включите Facebook и добавьте группу."
                );
            }
            let cancel = app.begin("Подключение…")?;
            let app = app.clone();
            tokio::spawn(async move {
                let result = match request.action.as_str() {
                    "facebook" => facebook::login(&app, &cancel).await,
                    "telegram" => {
                        telegram::login(
                            &app,
                            config.as_ref().expect("telegram settings"),
                            request.by_phone.unwrap_or(false),
                            &cancel,
                        )
                        .await
                    }
                    _ => {
                        let result = facebook::run(
                            &app,
                            config.as_ref().expect("verification settings"),
                            true,
                            &cancel,
                        )
                        .await;
                        if result.is_ok() && !cancel.is_cancelled() {
                            app.emit("Проверка отправок Facebook завершена.", "info");
                        }
                        result
                    }
                };
                if let Err(error) = result {
                    if !cancel.is_cancelled() {
                        app.fail(format!("{error:#}"));
                    }
                }
                app.refresh_pending();
                app.finish();
            });
        }
        _ => bail!("Неизвестная команда."),
    }
    Ok(())
}

async fn schedule(
    app: &App,
    config: Settings,
    interval: u64,
    first: Option<NaiveTime>,
    window: &calendar::Window,
    cancel: &CancellationToken,
    verify: &Notify,
) -> Result<()> {
    use chrono::TimeZone;
    let start = Local::now();
    let now = start.naive_local();
    let mut next = first
        .map(|first| {
            let mut when = now.date().and_time(first);
            if when <= now {
                when += TimeDelta::days(1);
            }
            Local
                .from_local_datetime(&when)
                .earliest()
                .unwrap_or_else(|| start + (when - now))
        })
        .unwrap_or(start);
    app.emit("Расписание запущено.", "info");
    let check_facebook = config.facebook_enabled && !config.facebook.trim().is_empty();
    let mut next_check = if first.is_some() {
        Instant::now()
    } else {
        Instant::now() + Duration::from_secs(60)
    };
    let mut telegram_retry = Instant::now();
    loop {
        if cancel.is_cancelled() {
            break;
        }
        let delay = (window.next(next)? - Local::now())
            .to_std()
            .unwrap_or_default();
        if !delay.is_zero() {
            let start = Instant::now();
            let end = start + delay;
            {
                let mut state = app.state();
                state.waiting = Some((start, end));
                state.status = "До следующего запуска".into();
            }
            while Instant::now() < end && !cancel.is_cancelled() {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep_until(end.into()) => break,
                    _ = async {
                        tokio::select! {
                            _ = tokio::time::sleep_until(next_check.into()) => (),
                            _ = verify.notified() => (),
                        }
                    }, if check_facebook => {
                        if let Err(error) = facebook::run(app, &config, true, cancel).await {
                            if !cancel.is_cancelled() {
                                app.emit(format!("Facebook · проверка продолжится · {error:#}"), "error");
                            }
                        }
                        app.refresh_pending();
                        next_check = Instant::now() + Duration::from_secs(60);
                    }
                }
            }
        }
        if cancel.is_cancelled() {
            break;
        }
        if !window.allows(Local::now()) {
            next = Local::now();
            continue;
        }
        {
            let mut state = app.state();
            state.waiting = None;
            state.publishing = true;
            state.status = "Публикация…".into();
        }
        if config.steam_enabled && !config.steam_targets.is_empty() {
            match steam::queue(app, &config) {
                Ok(0) => (),
                Ok(count) => app.emit(format!("Steam · подготовлено черновиков: {count}"), "info"),
                Err(error) => app.emit(format!("Steam · ошибка подготовки: {error:#}"), "error"),
            }
        }
        let telegram = async {
            if config.telegram_enabled
                && !config.telegram.trim().is_empty()
                && Instant::now() >= telegram_retry
            {
                match telegram::publish(app, &config, cancel).await {
                    Ok(Some(wait)) => telegram_retry = Instant::now() + wait,
                    Ok(None) => (),
                    Err(error) if !cancel.is_cancelled() => {
                        app.emit(format!("Telegram: {error:#}"), "error")
                    }
                    Err(_) => (),
                }
            }
        };
        let facebook = async {
            if check_facebook {
                if let Err(error) = facebook::run(app, &config, false, cancel).await {
                    if !cancel.is_cancelled() {
                        app.emit(format!("Facebook: {error:#}"), "error");
                    }
                }
            }
            app.refresh_pending();
        };
        tokio::join!(telegram, facebook);
        next_check = Instant::now() + Duration::from_secs(60);
        app.state().publishing = false;
        next = Local::now() + TimeDelta::minutes(interval as i64);
    }
    app.emit("Расписание остановлено.", "info");
    Ok(())
}

async fn thumbnail(
    State(app): State<App>,
    ExtractPath((revision, index)): ExtractPath<(u64, usize)>,
) -> Response {
    let path = {
        let state = app.state();
        if state.images_revision != revision {
            return StatusCode::NOT_FOUND.into_response();
        }
        state.config.images.get(index).cloned()
    };
    let Some(path) = path else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let rendered = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let mut image = image::ImageReader::open(path)?.with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        image.limits(limits);
        let image = image.decode()?.thumbnail(320, 200);
        let mut jpeg = Vec::new();
        image.write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )?;
        Ok(jpeg)
    })
    .await;
    match rendered {
        Ok(Ok(bytes)) => ([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn asset(content_type: &'static str, text: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, content_type)], text)
}

async fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut serve = false;
    let mut root = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--serve") => serve = true,
            Some("--data-dir") => {
                root = Some(PathBuf::from(
                    args.next().context("Требуется путь после --data-dir.")?,
                ))
            }
            _ => bail!("Неизвестный параметр запуска."),
        }
    }
    let isolated = root.is_some();
    let root = root.unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
            .join("CS2TradePublisher")
    });
    std::fs::create_dir_all(&root)?;
    let root = std::path::absolute(root)?;
    #[cfg(windows)]
    let _instance_lock = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .open(root.join("cs2-rust.lock"))
            .context(
                "Не удалось открыть папку данных. Проверьте, не запущена ли уже Rust-версия.",
            )?
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin: Arc<str> = format!("http://{}", listener.local_addr()?).into();
    let app = App {
        inner: Arc::new(Mutex::new(Workspace {
            config: Settings::load(&root)?,
            images_revision: 1,
            logs: history::load(&root).unwrap_or_default(),
            selecting: false,
            job: None,
            verify: None,
            waiting: None,
            publishing: false,
            status: "Готово к настройке".into(),
            notice: Value::Null,
            qr: Value::Null,
            prompt: None,
            pending: 0,
            steam_profiles: json!([]),
            steam_drafts: json!([]),
            update: None,
            updating: false,
            update_ready: self_update::ready_marker(),
            campaigns: campaigns::load(&root)?,
            editor_revision: 0,
            deliveries: history::deliveries(&root)?,
        })),
        root: Arc::new(root),
        origin,
        isolated,
        shutdown: CancellationToken::new(),
    };
    app.emit("Укажите группы и нажмите «Запустить».", "info");
    app.refresh_pending();
    app.refresh_steam()?;
    let update_app = app.clone();
    tokio::spawn(async move {
        if let Ok(Some(update)) = updates::available().await {
            update_app.state().update = Some(update);
        }
    });
    let token = format!("/{}", uuid::Uuid::new_v4().simple());
    let pages = Router::new()
        .route(&format!("{token}/"), get(|| async { asset("text/html; charset=utf-8", include_str!("../app_ui/index.html")) }))
        .route(&format!("{token}/desktop.css"), get(|| async { asset("text/css; charset=utf-8", include_str!("../app_ui/desktop.css")) }))
        .route(&format!("{token}/app.js"), get(|| async { asset("text/javascript; charset=utf-8", include_str!("../app_ui/app.js")) }))
        .route(&format!("{token}/state"), get(read_state))
        .route(&format!("{token}/action"), post(handle))
        .route(&format!("{token}/thumb/{{revision}}/{{index}}"), get(thumbnail))
        .with_state(app.clone())
        .layer(axum::middleware::map_response(|mut response: Response| async move {
            let headers = response.headers_mut();
            headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
            headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
            headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
            headers.insert(header::CONTENT_SECURITY_POLICY, concat!(
                "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; ",
                "img-src 'self' data:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"
            ).parse().unwrap());
            response
        }));
    let url = format!("{}{token}/", app.origin);
    if serve {
        println!("{url}");
        tokio::select! {
            result = axum::serve(listener, pages) => result?,
            _ = app.shutdown.cancelled() => (),
        }
    } else {
        let ui_dir = tempfile::tempdir()?;
        let argument = format!("--app={url}");
        let mut browser = chrome::launch(ui_dir.path(), &[&argument, "--window-size=1440,1010"])?;
        tokio::select! {
            result = axum::serve(listener, pages) => result?,
            _ = app.shutdown.cancelled() => (),
            result = browser.wait() => {
                if let Some(job) = app.state().job.clone() { job.cancel(); }
                result?;
            },
        }
    }
    Ok(())
}

fn write_error(path: &Path, error: &anyhow::Error) {
    let _ = std::fs::write(path, format!("{error:#}\n"));
    eprintln!("{error:#}");
}

#[tokio::main]
async fn main() {
    let mut arguments = std::env::args_os().skip(1);
    let result = if arguments.next().as_deref() == Some(std::ffi::OsStr::new("--apply-update")) {
        self_update::apply(arguments)
    } else {
        run().await
    };
    if let Err(error) = result {
        write_error(
            &std::env::temp_dir().join("cs2-trade-publisher-error.txt"),
            &error,
        );
        if !std::env::args_os().any(|arg| arg == "--serve") {
            rfd::MessageDialog::new()
                .set_title("CS2RATE Publisher")
                .set_description(format!("{error:#}"))
                .set_level(rfd::MessageLevel::Error)
                .show();
        }
        std::process::exit(1);
    }
}
