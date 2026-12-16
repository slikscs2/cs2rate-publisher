use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use url::Url;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub trade: String,
    pub ad: String,
    pub images: Vec<PathBuf>,
    #[serde(rename = "Telegram")]
    pub telegram: String,
    #[serde(rename = "Facebook")]
    pub facebook: String,
    #[serde(rename = "Telegram_enabled")]
    pub telegram_enabled: bool,
    #[serde(rename = "Facebook_enabled")]
    pub facebook_enabled: bool,
    pub steam_enabled: bool,
    pub steam_targets: Vec<crate::steam::Target>,
    pub api: String,
    pub hash: String,
    pub interval: String,
    pub first_run: String,
    pub weekdays: Vec<u8>,
    pub window_from: String,
    pub window_to: String,
    pub startup: bool,
    #[serde(skip_serializing)]
    pub approved: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            trade: String::new(),
            ad: String::new(),
            images: Vec::new(),
            telegram: String::new(),
            facebook: String::new(),
            telegram_enabled: true,
            facebook_enabled: true,
            steam_enabled: false,
            steam_targets: Vec::new(),
            api: String::new(),
            hash: String::new(),
            interval: "65".into(),
            first_run: String::new(),
            weekdays: (0..7).collect(),
            window_from: String::new(),
            window_to: String::new(),
            startup: false,
            approved: false,
        }
    }
}

pub fn entries(value: &str) -> Vec<&str> {
    let mut seen = HashSet::new();
    value
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && seen.insert(*line))
        .collect()
}

pub fn facebook_group(value: &str) -> Result<(Url, String)> {
    let url = Url::parse(value)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && matches!(
                url.host_str(),
                Some("facebook.com" | "www.facebook.com" | "m.facebook.com")
            ),
        "Укажите прямую ссылку на группу Facebook."
    );
    let slug = url
        .path()
        .strip_prefix("/groups/")
        .unwrap_or("")
        .trim_end_matches('/');
    ensure!(
        slug.split('.').all(|part| !part.is_empty()
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))),
        "Укажите прямую ссылку на группу Facebook."
    );
    let key = format!("/groups/{}", slug.to_ascii_lowercase());
    Ok((url, key))
}

impl Settings {
    pub fn load(root: &Path) -> Result<Self> {
        match std::fs::read(root.join("settings.json")) {
            Ok(data) => serde_json::from_slice(&data).context("Не удалось прочитать settings.json"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, root: &Path, configure_startup: bool) -> Result<()> {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.as_file().sync_all()?;
        file.persist(root.join("settings.json"))?;
        if configure_startup {
            self.configure_startup()?;
        }
        Ok(())
    }

    fn configure_startup(&self) -> Result<()> {
        let folder =
            PathBuf::from(std::env::var_os("APPDATA").context("Папка APPDATA недоступна")?)
                .join("Microsoft/Windows/Start Menu/Programs/Startup");
        let script = folder.join("CS2TradePublisher.cmd");
        if self.startup {
            std::fs::create_dir_all(folder)?;
            let exe = std::env::current_exe()?
                .to_string_lossy()
                .replace('%', "%%");
            std::fs::write(
                script,
                format!("@echo off\r\nchcp 65001 >nul\r\nstart \"\" \"{exe}\"\r\n"),
            )?;
        } else if let Err(error) = std::fs::remove_file(script) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error.into());
            }
        }
        Ok(())
    }

    pub fn api_id(&self) -> Result<i32> {
        let id = self
            .api
            .trim()
            .parse::<i32>()
            .context("Проверьте API ID Telegram.")?;
        ensure!(
            id > 0 && !self.hash.trim().is_empty(),
            "Укажите API ID и API Hash Telegram."
        );
        Ok(id)
    }

    pub fn message(&self) -> String {
        [self.ad.trim(), self.trade.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn validate(&self) -> Result<(u64, Option<chrono::NaiveTime>)> {
        crate::calendar::Window::parse(self)?;
        ensure!(
            self.approved,
            "Подтвердите, что группы и чаты разрешают публикации."
        );
        ensure!(!self.ad.trim().is_empty(), "Введите текст объявления.");
        if !self.trade.is_empty() {
            let link = Url::parse(&self.trade).context("Проверьте ссылку Steam на обмен.")?;
            let partners = link
                .query_pairs()
                .filter_map(|(key, value)| (key == "partner").then_some(value))
                .collect::<Vec<_>>();
            let tokens = link
                .query_pairs()
                .filter_map(|(key, value)| (key == "token").then_some(value))
                .collect::<Vec<_>>();
            ensure!(
                link.scheme() == "https"
                    && link.username().is_empty()
                    && link.password().is_none()
                    && link.port().is_none()
                    && matches!(
                        link.host_str(),
                        Some("steamcommunity.com" | "www.steamcommunity.com")
                    )
                    && matches!(link.path(), "/tradeoffer/new" | "/tradeoffer/new/")
                    && matches!(partners.as_slice(), [value] if value.len() <= 10
                        && value.bytes().all(|c| c.is_ascii_digit())
                        && value.parse::<u32>().is_ok_and(|number| number > 0))
                    && matches!(tokens.as_slice(), [token] if !token.is_empty()
                        && token.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))),
                "Проверьте ссылку Steam на обмен."
            );
        }
        ensure!(
            self.images.iter().all(|path| path.is_file()),
            "Один из скриншотов недоступен."
        );
        let telegram = self.telegram_enabled && !entries(&self.telegram).is_empty();
        let facebook = self.facebook_enabled && !entries(&self.facebook).is_empty();
        ensure!(
            telegram || facebook || (self.steam_enabled && !self.steam_targets.is_empty()),
            "Добавьте хотя бы один чат или группу."
        );
        if telegram {
            self.api_id()?;
        }
        if facebook {
            for url in entries(&self.facebook) {
                facebook_group(url)?;
            }
        }
        if self.steam_enabled {
            let mut groups = HashSet::new();
            for target in &self.steam_targets {
                ensure!(
                    groups.insert(crate::steam::group(&target.url)?),
                    "Для одной группы Steam выберите один профиль."
                );
            }
        }
        let interval = self
            .interval
            .parse::<u64>()
            .context("Введите интервал в минутах.")?;
        ensure!(
            (1..=43200).contains(&interval),
            "Интервал должен быть от 1 до 43 200 минут."
        );
        let first = if self.first_run.trim().is_empty() {
            None
        } else {
            Some(
                chrono::NaiveTime::parse_from_str(self.first_run.trim(), "%H:%M")
                    .context("Введите время первого цикла в формате ЧЧ:ММ.")?,
            )
        };
        Ok((interval, first))
    }
}
