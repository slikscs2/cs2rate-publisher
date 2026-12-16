use crate::updates::Update;
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Url, redirect::Policy};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr::null,
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
    Storage::FileSystem::ReplaceFileW,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

const STAGE: &str = ".cs2rate-update-";
const HELPER: &str = "apply.exe";
const DOWNLOADED: &str = "next.exe";
const BACKUP: &str = "previous.exe";
const READY: &str = "ready";
const READY_ENV: &str = "CS2RATE_UPDATE_READY";
const GITHUB_HOSTS: &[&str] = &[
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];

fn trusted(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url
            .host_str()
            .is_some_and(|host| GITHUB_HOSTS.contains(&host))
}

fn digest_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut header = [0; 2];
    file.read_exact(&mut header)?;
    ensure!(&header == b"MZ", "Скачанный файл не является Windows EXE.");
    let mut hasher = Sha256::new();
    hasher.update(header);
    io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub struct Prepared {
    directory: TempDir,
    target: PathBuf,
    sha256: String,
}

pub async fn prepare(update: &Update) -> Result<Prepared> {
    let target = std::env::current_exe().context("Не удалось определить путь к программе.")?;
    let parent = target.parent().context("Папка приложения недоступна.")?;
    let directory = tempfile::Builder::new()
        .prefix(STAGE)
        .tempdir_in(parent)
        .context("Не удалось записать обновление в папку приложения. Скачайте EXE вручную.")?;
    let client = Client::builder()
        .user_agent(concat!("CS2RATE-Publisher/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(90))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && trusted(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("Недоверенный адрес скачивания.")
            }
        }))
        .build()?;
    let mut response = client
        .get(&update.download_url)
        .send()
        .await?
        .error_for_status()?;
    let mut destination = tokio::fs::File::create(directory.path().join(DOWNLOADED)).await?;
    let mut size = 0u64;
    let mut hash = Sha256::new();
    while let Some(chunk) = response.chunk().await? {
        size += chunk.len() as u64;
        ensure!(
            size <= update.size,
            "Размер скачанного EXE не совпадает с релизом GitHub."
        );
        hash.update(&chunk);
        destination.write_all(&chunk).await?;
    }
    destination.sync_all().await?;
    drop(destination);
    ensure!(
        size == update.size && format!("{:x}", hash.finalize()) == update.sha256,
        "Проверка SHA-256 скачанного EXE не прошла."
    );
    tokio::fs::copy(&target, directory.path().join(HELPER)).await?;
    Ok(Prepared {
        directory,
        target,
        sha256: update.sha256.clone(),
    })
}

impl Prepared {
    pub fn handoff(self) -> Result<()> {
        Command::new(self.directory.path().join(HELPER))
            .env_remove(READY_ENV)
            .arg("--apply-update")
            .arg(&self.target)
            .arg(std::process::id().to_string())
            .arg(&self.sha256)
            .args(std::env::args_os().skip(1))
            .spawn()
            .context("Не удалось запустить помощник обновления.")?;
        let _ = self.directory.keep();
        Ok(())
    }
}

fn stage_for(target: &Path, stage: &Path) -> Result<PathBuf> {
    let stage = fs::canonicalize(stage)?;
    let parent = target.parent().context("Папка приложения недоступна.")?;
    ensure!(
        stage.parent() == Some(fs::canonicalize(parent)?.as_path())
            && stage
                .file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| name.starts_with(STAGE)),
        "Папка обновления не соответствует расположению программы."
    );
    Ok(stage)
}

pub fn ready_marker() -> Option<PathBuf> {
    let marker = PathBuf::from(std::env::var_os(READY_ENV)?);
    if marker.file_name()? != READY {
        return None;
    }
    stage_for(&std::env::current_exe().ok()?, marker.parent()?)
        .ok()
        .map(|stage| stage.join(READY))
}

pub fn signal_ready(marker: PathBuf) {
    if OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
        .is_err()
    {
        return;
    }
    tokio::spawn(async move {
        let stage = marker.parent().expect("ready marker parent");
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if !stage.join(BACKUP).exists() && fs::remove_file(stage.join(HELPER)).is_ok() {
                let _ = fs::remove_file(&marker);
                let _ = fs::remove_dir(stage);
                break;
            }
        }
    });
}

fn wait_for_parent(pid: u32) -> Result<()> {
    // The synchronize-only handle pins the old process while we wait for its EXE to unlock.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(());
        }
        return Err(error).context("Не удалось дождаться завершения программы.");
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let status = unsafe { WaitForSingleObject(handle.as_raw_handle(), 45_000) };
    ensure!(status == WAIT_OBJECT_0, "Предыдущая версия ещё работает.");
    Ok(())
}

fn replace(target: &Path, source: &Path, backup: Option<&Path>) -> io::Result<()> {
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }
    let target = wide(target);
    let source = wide(source);
    let backup = backup.map(wide);
    // ReplaceFileW operates on three paths on the same volume and keeps a copy of the old EXE.
    let ok = unsafe {
        ReplaceFileW(
            target.as_ptr(),
            source.as_ptr(),
            backup.as_ref().map_or(null(), |p| p.as_ptr()),
            0,
            null(),
            null(),
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn launch(target: &Path, args: &[OsString], marker: Option<&Path>) -> io::Result<Child> {
    let mut command = Command::new(target);
    command.args(args).env_remove(READY_ENV);
    if let Some(marker) = marker {
        command.env(READY_ENV, marker);
    }
    command.spawn()
}

fn restore(target: &Path, backup: &Path, args: &[OsString]) -> Result<()> {
    if backup.exists() {
        if target.exists() {
            replace(target, backup, None)?;
        } else {
            fs::rename(backup, target)?;
        }
    }
    launch(target, args, None).context("Не удалось перезапустить прежнюю версию.")?;
    Ok(())
}

fn await_ready(mut child: Child, marker: &Path) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(result) = child.try_wait()? {
            bail!("Новая версия завершилась при запуске ({result}).");
        }
        if marker.is_file() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait()?;
            bail!("Новая версия не успела открыть интерфейс.");
        }
        thread::sleep(Duration::from_millis(125));
    }
}

pub fn apply(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let target = PathBuf::from(args.next().context("Не указан заменяемый EXE.")?);
    ensure!(
        target.is_absolute()
            && target
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
        "Некорректный путь к программе."
    );
    let pid: u32 = args
        .next()
        .and_then(|value| value.to_str()?.parse().ok())
        .filter(|pid| *pid != 0)
        .context("Не указан процесс программы.")?;
    let sha256 = args
        .next()
        .and_then(|value| value.into_string().ok())
        .context("Не указана контрольная сумма.")?;
    let args: Vec<_> = args.collect();
    let helper = std::env::current_exe()?;
    ensure!(
        helper.file_name() == Some(OsStr::new(HELPER)),
        "Некорректный помощник обновления."
    );
    let stage = stage_for(
        &target,
        helper.parent().context("Папка обновления недоступна.")?,
    )?;
    let downloaded = stage.join(DOWNLOADED);
    let backup = stage.join(BACKUP);
    let marker = stage.join(READY);
    ensure!(
        !marker.exists() && !backup.exists(),
        "Обновление уже запускалось."
    );
    wait_for_parent(pid)?;

    let result = (|| -> Result<()> {
        ensure!(
            digest_file(&downloaded)? == sha256,
            "Контрольная сумма EXE изменилась."
        );
        replace(&target, &downloaded, Some(&backup)).context("Не удалось заменить EXE.")?;
        let child =
            launch(&target, &args, Some(&marker)).context("Не удалось запустить новую версию.")?;
        await_ready(child, &marker)?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            let _ = fs::remove_file(backup);
            Ok(())
        }
        Err(error) => {
            restore(&target, &backup, &args).with_context(|| {
                format!(
                    "{error:#}. Резервный EXE при наличии сохранён в {}",
                    stage.display()
                )
            })?;
            Err(error.context("Обновление отменено, запущена прежняя версия"))
        }
    }
}
