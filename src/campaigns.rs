use crate::Settings;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_BACKUP: u64 = 96 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct Campaign {
    pub id: Uuid,
    pub name: String,
    pub draft: Settings,
}

#[derive(Serialize, Deserialize)]
struct Backup {
    version: u8,
    campaigns: Vec<PortableCampaign>,
}

#[derive(Serialize, Deserialize)]
struct PortableCampaign {
    name: String,
    draft: Settings,
    pictures: Vec<Picture>,
}

#[derive(Serialize, Deserialize)]
struct Picture {
    filename: String,
    contents: String,
}

pub fn clean(mut draft: Settings) -> Settings {
    draft.api.clear();
    draft.hash.clear();
    draft.startup = false;
    draft.approved = false;
    draft
}

pub fn load(root: &Path) -> Result<Vec<Campaign>> {
    match fs::read(root.join("campaigns.json")) {
        Ok(data) => serde_json::from_slice(&data).context("Не удалось прочитать кампании."),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

pub fn save(root: &Path, list: &[Campaign]) -> Result<()> {
    write_atomic(
        &root.join("campaigns.json"),
        &serde_json::to_vec_pretty(list)?,
    )
}

fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let mut temporary =
        tempfile::NamedTempFile::new_in(path.parent().context("Папка не найдена.")?)?;
    temporary.write_all(contents)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    Ok(())
}

pub fn name(text: &str) -> Result<String> {
    let trimmed = text.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.chars().count() <= 80,
        "Введите название кампании длиной до 80 символов."
    );
    Ok(trimmed.into())
}

pub fn export(path: &Path, list: Vec<Campaign>) -> Result<()> {
    let mut campaigns = Vec::new();
    let mut total = 0u64;
    for campaign in list {
        let mut draft = clean(campaign.draft);
        let mut pictures = Vec::new();
        for path in std::mem::take(&mut draft.images) {
            let file = fs::File::open(&path)
                .with_context(|| format!("Недоступен скриншот {}", path.display()))?;
            let mut data = Vec::new();
            file.take(MAX_BACKUP / 2 - total + 1)
                .read_to_end(&mut data)?;
            total += data.len() as u64;
            ensure!(
                total <= MAX_BACKUP / 2,
                "Скриншоты занимают слишком много места для резервной копии."
            );
            pictures.push(Picture {
                filename: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
                contents: STANDARD.encode(data),
            });
        }
        for group in &mut draft.steam_targets {
            group.profile = Uuid::nil();
        }
        campaigns.push(PortableCampaign {
            name: campaign.name,
            draft,
            pictures,
        });
    }
    let bytes = serde_json::to_vec(&Backup {
        version: 1,
        campaigns,
    })?;
    ensure!(
        bytes.len() as u64 <= MAX_BACKUP,
        "Резервная копия слишком большая."
    );
    write_atomic(path, &bytes)
}

pub fn import(root: &Path, path: &Path) -> Result<Vec<Campaign>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BACKUP + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_BACKUP,
        "Резервная копия слишком большая."
    );
    let backup: Backup = serde_json::from_slice(&bytes)
        .context("Откройте JSON-копию кампаний CS2RATE Publisher.")?;
    ensure!(
        backup.version == 1,
        "Эта версия резервной копии не поддерживается."
    );
    let images = tempfile::Builder::new()
        .prefix("campaign-images-")
        .tempdir_in(root)?;
    let mut list = load(root)?;
    for item in backup.campaigns {
        let id = Uuid::new_v4();
        let mut draft = clean(item.draft);
        draft.images.clear();
        let name = name(&item.name)?;
        let folder = images.path().join(id.to_string());
        if !item.pictures.is_empty() {
            fs::create_dir(&folder)?;
        }
        for (index, picture) in item.pictures.into_iter().enumerate() {
            let contents = STANDARD.decode(picture.contents)?;
            let extension = match image::guess_format(&contents)? {
                image::ImageFormat::Png => "png",
                image::ImageFormat::Jpeg => "jpg",
                _ => anyhow::bail!("Резервная копия содержит неподдерживаемый скриншот."),
            };
            let stem = PathBuf::from(picture.filename)
                .file_stem()
                .and_then(|value| value.to_str())
                .map(|value| {
                    value
                        .chars()
                        .filter(|ch| ch.is_alphanumeric() || *ch == '-')
                        .take(50)
                        .collect::<String>()
                })
                .unwrap_or_default();
            let path = folder.join(format!("{index}-{stem}.{extension}"));
            fs::write(&path, contents)?;
            draft.images.push(path);
        }
        for group in &mut draft.steam_targets {
            group.profile = Uuid::nil();
        }
        list.push(Campaign { id, name, draft });
    }
    save(root, &list)?;
    let _ = images.keep();
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_round_trip_keeps_pictures_without_account_fields() {
        let root = tempfile::tempdir().unwrap();
        let image_path = root.path().join("example.png");
        image::RgbImage::new(1, 1).save(&image_path).unwrap();
        let draft = Settings {
            ad: "Обмен".into(),
            api: "12345".into(),
            hash: "fixture-private".into(),
            startup: true,
            approved: true,
            images: vec![image_path.clone()],
            weekdays: vec![0, 4],
            steam_targets: vec![crate::steam::Target {
                profile: Uuid::new_v4(),
                url: "https://steamcommunity.com/groups/demo/".into(),
            }],
            ..Settings::default()
        };
        let backup = root.path().join("test.json");
        export(
            &backup,
            vec![Campaign {
                id: Uuid::new_v4(),
                name: "Ножи".into(),
                draft,
            }],
        )
        .unwrap();
        let raw = fs::read_to_string(&backup).unwrap();
        assert!(!raw.contains("fixture-private"));
        assert!(!raw.contains("12345"));
        let campaigns = import(root.path(), &backup).unwrap();
        assert_eq!(campaigns[0].draft.weekdays, vec![0, 4]);
        assert_eq!(campaigns[0].draft.steam_targets[0].profile, Uuid::nil());
        assert_eq!(
            fs::read(&campaigns[0].draft.images[0]).unwrap(),
            fs::read(image_path).unwrap()
        );
    }
}
