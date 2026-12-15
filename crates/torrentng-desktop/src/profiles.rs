//! Local named server profiles shared with the read-only and inbox tools.
use crate::config::{self, RemoteConfig};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Server {
    url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    token_file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    inbox_file: String,
    destination: String,
    reserve_bytes: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    vault: bool,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Directory {
    target: BTreeMap<String, Server>,
}
pub fn path() -> PathBuf {
    config::config_dir().join("targets.toml")
}

pub(crate) fn check_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "Use a full server URL.")?;
    if url.contains('\\')
        || url.chars().any(char::is_whitespace)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host().is_none()
        || !(parsed.scheme() == "https"
            || parsed.scheme() == "http"
                && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
    {
        return Err("Use HTTPS or loopback HTTP without credentials, query or fragment.".into());
    }
    Ok(())
}
impl Server {
    fn validate(&self, name: &str) -> Result<(), String> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || name.starts_with('-')
        {
            return Err("Use a profile name with letters, digits, dashes or underscores.".into());
        }
        check_url(&self.url)?;
        if self.vault != self.token_file.is_empty() {
            return Err("Choose exactly one credential source.".into());
        }
        if self.destination.trim().is_empty() {
            return Err("Enter a download root on the server.".into());
        }
        Ok(())
    }
}
fn read(file: &Path) -> Result<(Directory, String), String> {
    let data = match file.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() <= 256 * 1024 => {
            std::fs::read_to_string(file).map_err(|_| "Could not read profiles.")?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        _ => return Err("Choose a regular profile file below 256 KiB.".into()),
    };
    Ok((
        toml::from_str(&data).map_err(|_| "Invalid targets.toml. Check fields before editing.")?,
        data,
    ))
}
fn store(file: &Path, before: &str, name: &str, server: &Server) -> Result<String, String> {
    server.validate(name)?;
    let (mut directory, current) = read(file)?;
    if before != current {
        return Err("Profiles changed. Reopen Settings.".into());
    }
    directory.target.insert(name.into(), server.clone());
    let data = toml::to_string_pretty(&directory).map_err(|_| "Could not encode profiles.")?;
    let dir = file.parent().ok_or("Missing profile folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(data.as_bytes())
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    tmp.persist(file).map_err(|e| e.to_string())?;
    Ok(data)
}
#[cfg(any(windows, test))]
mod wincred;

#[cfg(windows)]
async fn lookup(url: &str) -> Result<String, String> {
    let url = url.to_owned();
    tokio::time::timeout(
        Duration::from_secs(30),
        tokio::task::spawn_blocking(move || wincred::read(&url)),
    )
    .await
    .map_err(|_| "Credential store timed out.")?
    .map_err(|_| "Could not read Windows Credential Manager.")?
}

#[cfg(not(windows))]
async fn lookup(url: &str) -> Result<String, String> {
    // Keychain service and Secret Service attributes are scoped to this exact URL.
    // Secrets never appear on a command line.
    let (bin, args) = if cfg!(target_os = "macos") {
        (
            "/usr/bin/security",
            vec!["find-generic-password", "-s", "TorrentNG", "-a", url, "-w"],
        )
    } else if cfg!(target_os = "linux") {
        (
            "/usr/bin/secret-tool",
            vec!["lookup", "application", "TorrentNG", "server", url],
        )
    } else {
        return Err("Use a private token file on this platform.".into());
    };
    let mut command = tokio::process::Command::new(bin);
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        command.kill_on_drop(true).args(args).output(),
    )
    .await
    .map_err(|_| "Credential store timed out.")?
    .map_err(|_| "System credential tool unavailable.")?;
    if !output.status.success() {
        return Err("Unlock the system vault and check the server entry.".into());
    }
    String::from_utf8(output.stdout).map_err(|_| "Invalid vault entry.".into())
}
pub async fn token(file: &Path, remote: &RemoteConfig) -> Result<String, String> {
    let (directory, _) = read(file)?;
    let server = directory
        .target
        .get(&remote.profile)
        .ok_or("Saved profile missing. Open Settings.")?;
    server.validate(&remote.profile)?;
    if server.url != remote.url {
        return Err("Server address changed. Select the saved profile again.".into());
    }
    let value = if server.vault {
        lookup(&server.url).await?
    } else {
        let key = file
            .parent()
            .ok_or("Missing profile directory")?
            .join(&server.token_file);
        let info = key
            .symlink_metadata()
            .map_err(|_| "Cannot access the profile token file.")?;
        if !info.is_file() || info.len() > 16384 {
            return Err("Use a small regular token file.".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if info.permissions().mode() & 0o077 != 0 {
                return Err("Restrict the token file to its owner (mode 600).".into());
            }
        }
        std::fs::read_to_string(key).map_err(|_| "Could not read the profile token.")?
    };
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Expected a single API token.".into());
    }
    Ok(value.into())
}

#[derive(Default)]
pub struct Editor {
    directory: Directory,
    before: String,
    name: String,
    draft: Server,
    status: String,
    replace: bool,
    loaded: bool,
}
impl Editor {
    pub fn show(&mut self, ui: &mut egui::Ui, remote: &mut RemoteConfig) {
        ui.collapsing("Saved servers", |ui| self.form(ui, remote));
    }

    fn form(&mut self, ui: &mut egui::Ui, remote: &mut RemoteConfig) {
        if !self.loaded {
            match read(&path()) {
                Ok((d, text)) => {
                    self.directory = d;
                    self.before = text;
                    self.loaded = true;
                    self.draft.url = remote.url.clone();
                }
                Err(e) => {
                    ui.label(e);
                    return;
                }
            }
        }
        ui.label("Profiles are also available to Tools. Saving changes the profile immediately. Choose Use profile and apply Settings to connect.");
        for (name, server) in &self.directory.target {
            ui.push_id(name, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(name);
                    if ui.button("Edit").clicked() {
                        self.name = name.clone();
                        self.draft = server.clone();
                        self.replace = false;
                    }
                    if ui.button("Use profile").clicked() {
                        remote.profile = name.clone();
                        remote.url = server.url.clone();
                        remote.token.clear();
                        self.status = format!("Selected {name}. Apply Settings to connect.");
                    }
                });
            });
        }
        {
            let mut changed = false;
            if cfg!(any(target_os = "linux", target_os = "macos", windows))
                && ui
                    .checkbox(&mut self.draft.vault, "Look up token in system vault")
                    .changed()
            {
                self.draft.token_file.clear();
                changed = true;
            }
            let vault = self.draft.vault;
            for (label, text) in [
                ("Profile name", &mut self.name),
                ("Endpoint", &mut self.draft.url),
                ("Download root", &mut self.draft.destination),
                ("Token file", &mut self.draft.token_file),
                ("Optional inbox token file", &mut self.draft.inbox_file),
            ] {
                if vault && label == "Token file" {
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    let id = ui.label(label).id;
                    changed |= ui.text_edit_singleline(text).labelled_by(id).changed();
                });
            }
            #[cfg(windows)]
            if vault && check_url(&self.draft.url).is_ok() {
                ui.label("Add a Windows Generic Credential. Use this address and paste the API token as its password.");
                let address = wincred::target(&self.draft.url);
                ui.monospace(&address);
                if ui.button("Copy credential address").clicked() {
                    ui.ctx().copy_text(address);
                }
            }
            if changed {
                self.replace = false
            }
        }
        let exists = self.directory.target.contains_key(&self.name);
        if exists {
            ui.checkbox(&mut self.replace, "Update the existing server profile");
        }
        if ui
            .add_enabled(!exists || self.replace, egui::Button::new("Save profile"))
            .clicked()
        {
            match store(&path(), &self.before, &self.name, &self.draft) {
                Ok(text) => {
                    self.before = text;
                    self.directory
                        .target
                        .insert(self.name.clone(), self.draft.clone());
                    self.status = "Saved".into();
                    self.replace = false;
                }
                Err(e) => self.status = e,
            }
        }
        ui.label(&self.status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Only exercised inside an explicitly provisioned disposable keyring.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[tokio::test]
    #[ignore = "requires the isolated profiles fixture"]
    async fn platform_vault_fixture() {
        let base = std::env::var("TORRENTNG_VAULT_FIXTURE").unwrap();
        assert!(base.starts_with("https://fixture.invalid/"));
        assert!(base.ends_with("/Team"));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("targets.toml");
        let mut server = Server {
            url: base,
            destination: "/storage".into(),
            vault: true,
            ..Server::default()
        };
        let saved = store(&p, "", "fixture", &server).unwrap();
        let mut remote = RemoteConfig {
            url: server.url.clone(),
            profile: "fixture".into(),
            token: String::new(),
        };
        assert_eq!(token(&p, &remote).await.unwrap(), "fixture-token");
        assert!(!saved.contains("fixture-token"));
        server.url.make_ascii_lowercase();
        remote.url.clone_from(&server.url);
        store(&p, &saved, "fixture", &server).unwrap();
        assert!(token(&p, &remote).await.is_err());
    }
    #[tokio::test]
    async fn profiles_bind_token_to_url_and_pick_up_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let mut key = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        key.write_all(b"test-credential").unwrap();
        let p = dir.path().join("targets.toml");
        let server = Server {
            url: "https://example.invalid".into(),
            destination: "/storage".into(),
            token_file: key.path().file_name().unwrap().to_string_lossy().into(),
            ..Server::default()
        };
        let data = store(&p, "", "nas", &server).unwrap();
        assert!(!data.contains("test-credential"));
        assert!(store(&p, "", "stale", &server).is_err());
        let mut remote = RemoteConfig {
            url: server.url,
            profile: "nas".into(),
            token: String::new(),
        };
        assert_eq!(token(&p, &remote).await.unwrap(), "test-credential");
        std::fs::write(key.path(), "updated").unwrap();
        assert_eq!(token(&p, &remote).await.unwrap(), "updated");
        remote.url = "https://other.invalid".into();
        assert!(token(&p, &remote).await.is_err());
        for url in [
            "http://remote.invalid",
            "https://user:pass@localhost",
            "https://localhost?key=token",
        ] {
            assert!(check_url(url).is_err())
        }
    }
}
