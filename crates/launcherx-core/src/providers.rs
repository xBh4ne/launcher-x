// SPDX-License-Identifier: GPL-3.0-or-later

//! Modular cover providers with automatic fallback.
//!
//! Each provider is enabled/configured through [`ProviderConfig`] and returns
//! a [`CoverCandidate`] (a direct image URL). The caller downloads the image
//! into the local cover cache and records the source in `cover_sources.json`.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::covers;
use crate::model::Game;
use crate::sgdb::{GridType, SgdbClient};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    SteamGridDb,
    Igdb,
    Rawg,
    LaunchBox,
    TheGamesDb,
    ScreenScraper,
    MobyGames,
}

impl ProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::SteamGridDb => "SteamGridDB",
            ProviderKind::Igdb => "IGDB",
            ProviderKind::Rawg => "RAWG",
            ProviderKind::LaunchBox => "LaunchBox",
            ProviderKind::TheGamesDb => "TheGamesDB",
            ProviderKind::ScreenScraper => "ScreenScraper",
            ProviderKind::MobyGames => "MobyGames",
        }
    }

    pub fn needs_key(self) -> bool {
        !matches!(self, ProviderKind::LaunchBox)
    }

    /// True when the images returned by this provider are usually landscape.
    pub fn is_landscape(self) -> bool {
        self == ProviderKind::Rawg
    }
}

impl std::fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Credentials and flags for one provider. Stored in `config.json` (private).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub enabled: bool,
    pub api_key: String,
    pub client_id: String,
    pub client_secret: String,
    pub username: String,
    pub password: String,
}

impl ProviderConfig {
    pub fn new(kind: ProviderKind) -> Self {
        Self {
            kind,
            enabled: kind == ProviderKind::SteamGridDb,
            api_key: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            username: String::new(),
            password: String::new(),
        }
    }

    pub fn has_credentials(&self) -> bool {
        match self.kind {
            ProviderKind::SteamGridDb
            | ProviderKind::Rawg
            | ProviderKind::TheGamesDb
            | ProviderKind::MobyGames => !self.api_key.trim().is_empty(),
            ProviderKind::Igdb => {
                !self.client_id.trim().is_empty() && !self.client_secret.trim().is_empty()
            }
            ProviderKind::ScreenScraper => {
                !self.username.trim().is_empty() && !self.password.trim().is_empty()
            }
            ProviderKind::LaunchBox => true,
        }
    }
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self::new(ProviderKind::SteamGridDb)
    }
}

pub fn default_configs() -> Vec<ProviderConfig> {
    [
        ProviderKind::SteamGridDb,
        ProviderKind::Igdb,
        ProviderKind::Rawg,
        ProviderKind::LaunchBox,
        ProviderKind::TheGamesDb,
        ProviderKind::ScreenScraper,
        ProviderKind::MobyGames,
    ]
    .into_iter()
    .map(ProviderConfig::new)
    .collect()
}

/// A cover image found by a provider, before downloading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverCandidate {
    pub url: String,
    pub provider: ProviderKind,
    pub resource_id: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("{0} is not configured")]
    NotConfigured(ProviderKind),
    #[error("no cover found")]
    NotFound,
    #[error("request failed: {0}")]
    Request(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(format!("LauncherX/{}", crate::VERSION))
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent()
}

/// Normalized name similarity (0..1). Used to avoid matching similarly named
/// games to the wrong cover.
pub fn name_score(a: &str, b: &str) -> f64 {
    let norm = |s: &str| -> String {
        s.to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let a = norm(a);
    let b = norm(b);
    if a == b {
        return 1.0;
    }
    let words: Vec<&str> = a.split(' ').filter(|w| w.len() > 1).collect();
    if words.is_empty() {
        return 0.0;
    }
    let other: Vec<&str> = b.split(' ').filter(|word| !word.is_empty()).collect();
    let hits = words.iter().filter(|word| b.contains(**word)).count();
    hits as f64 / words.len().max(other.len()) as f64
}

fn body_json(body: &mut ureq::Body) -> Result<serde_json::Value, ProviderError> {
    let bytes = body
        .read_to_vec()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| ProviderError::InvalidResponse(error.to_string()))
}

/// Queries a single provider. Never blocks the UI: call from a worker thread.
pub fn fetch(
    kind: ProviderKind,
    game: &Game,
    cfg: &ProviderConfig,
) -> Result<Option<CoverCandidate>, ProviderError> {
    if !cfg.enabled || !cfg.has_credentials() {
        return Err(ProviderError::NotConfigured(kind));
    }
    match kind {
        ProviderKind::SteamGridDb => fetch_sgdb(game, cfg),
        ProviderKind::Igdb => fetch_igdb(game, cfg),
        ProviderKind::Rawg => fetch_rawg(game, cfg),
        ProviderKind::LaunchBox => fetch_launchbox(game),
        ProviderKind::TheGamesDb => fetch_thegamesdb(game, cfg),
        ProviderKind::ScreenScraper => fetch_screenscraper(game, cfg),
        ProviderKind::MobyGames => fetch_mobygames(game, cfg),
    }
}

fn fetch_sgdb(game: &Game, cfg: &ProviderConfig) -> Result<Option<CoverCandidate>, ProviderError> {
    let client = SgdbClient::new(cfg.api_key.trim());
    let matches = client
        .search(&game.name)
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let best = matches
        .iter()
        .max_by(|a, b| {
            name_score(&game.name, &a.name)
                .partial_cmp(&name_score(&game.name, &b.name))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .filter(|item| name_score(&game.name, &item.name) >= 0.5)
        .ok_or(ProviderError::NotFound)?;
    let grids = client
        .grids(best.id, GridType::Static)
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let grid = grids.first().ok_or(ProviderError::NotFound)?;
    Ok(Some(CoverCandidate {
        url: grid.url.clone(),
        provider: ProviderKind::SteamGridDb,
        resource_id: grid.id.to_string(),
        title: best.name.clone(),
        width: grid.width,
        height: grid.height,
    }))
}

fn fetch_igdb(game: &Game, cfg: &ProviderConfig) -> Result<Option<CoverCandidate>, ProviderError> {
    let http = agent();
    let token_url = format!(
        "https://id.twitch.tv/oauth2/token?client_id={}&client_secret={}&grant_type=client_credentials",
        cfg.client_id.trim(),
        cfg.client_secret.trim()
    );
    let mut token_response = http
        .post(&token_url)
        .send_empty()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let token: serde_json::Value = body_json(token_response.body_mut())?;
    let access = token["access_token"]
        .as_str()
        .ok_or_else(|| ProviderError::InvalidResponse("missing access_token".into()))?;

    let query = format!(
        "search \"{}\"; fields name,cover.image_id,cover.width,cover.height; where version_parent = null; limit 8;",
        game.name.replace('"', "")
    );
    let mut response = http
        .post("https://api.igdb.com/v4/games")
        .header("Client-ID", cfg.client_id.trim())
        .header("Authorization", format!("Bearer {access}"))
        .header("Accept", "application/json")
        .send(query)
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let data = body_json(response.body_mut())?;
    let results = data
        .as_array()
        .ok_or_else(|| ProviderError::InvalidResponse("games".into()))?;
    let best = results
        .iter()
        .filter_map(|item| {
            let title = item["name"].as_str()?;
            let image = item["cover"]["image_id"].as_str()?;
            let score = name_score(&game.name, title);
            if score < 0.5 {
                return None;
            }
            Some((
                score,
                title.to_string(),
                image.to_string(),
                item["cover"]["width"].as_u64().unwrap_or(0) as u32,
                item["cover"]["height"].as_u64().unwrap_or(0) as u32,
            ))
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let (_, title, image, width, height) = best.ok_or(ProviderError::NotFound)?;
    Ok(Some(CoverCandidate {
        url: format!("https://images.igdb.com/igdb/image/upload/t_cover_big/{image}.jpg"),
        provider: ProviderKind::Igdb,
        resource_id: image,
        title,
        width,
        height,
    }))
}

fn fetch_rawg(game: &Game, cfg: &ProviderConfig) -> Result<Option<CoverCandidate>, ProviderError> {
    let http = agent();
    let url = format!(
        "https://api.rawg.io/api/games?key={}&search={}&search_precise=true&page_size=8",
        cfg.api_key.trim(),
        crate::util::url_escape(&game.name)
    );
    let mut response = http
        .get(&url)
        .call()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let data = body_json(response.body_mut())?;
    let results = data["results"]
        .as_array()
        .ok_or_else(|| ProviderError::InvalidResponse("results".into()))?;
    let best = results
        .iter()
        .filter_map(|item| {
            let title = item["name"].as_str()?;
            let image = item["background_image"].as_str()?;
            let score = name_score(&game.name, title);
            if score < 0.5 {
                return None;
            }
            Some((
                score,
                title.to_string(),
                image.to_string(),
                item["id"].to_string(),
            ))
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let (_, title, url, id) = best.ok_or(ProviderError::NotFound)?;
    Ok(Some(CoverCandidate {
        url,
        provider: ProviderKind::Rawg,
        resource_id: id,
        title,
        width: 1280,
        height: 720,
    }))
}

fn fetch_launchbox(game: &Game) -> Result<Option<CoverCandidate>, ProviderError> {
    let http = agent();
    let url = format!(
        "https://gamesdb.launchbox-app.com/games/search?game={}",
        crate::util::url_escape(&game.name)
    );
    let mut response = http
        .get(&url)
        .call()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let data = body_json(response.body_mut())?;
    let results = data
        .as_array()
        .ok_or_else(|| ProviderError::InvalidResponse("array".into()))?;
    let best = results
        .iter()
        .filter_map(|item| {
            let title = item["Name"].as_str()?;
            let image = item["ImagePath"].as_str()?;
            let score = name_score(&game.name, title);
            if score < 0.5 || image.is_empty() {
                return None;
            }
            Some((
                score,
                title.to_string(),
                image.to_string(),
                item["ID"].to_string(),
            ))
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let (_, title, url, id) = best.ok_or(ProviderError::NotFound)?;
    Ok(Some(CoverCandidate {
        url,
        provider: ProviderKind::LaunchBox,
        resource_id: id,
        title,
        width: 0,
        height: 0,
    }))
}

fn fetch_thegamesdb(
    game: &Game,
    cfg: &ProviderConfig,
) -> Result<Option<CoverCandidate>, ProviderError> {
    let http = agent();
    let url = format!(
        "https://api.thegamesdb.net/v1/Games/ByGameName?apikey={}&name={}",
        cfg.api_key.trim(),
        crate::util::url_escape(&game.name)
    );
    let mut response = http
        .get(&url)
        .call()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let data = body_json(response.body_mut())?;
    let games = data["data"]["games"]
        .as_array()
        .ok_or_else(|| ProviderError::InvalidResponse("games".into()))?;
    let best = games
        .iter()
        .filter_map(|item| {
            let title = item["game_name"].as_str()?;
            let score = name_score(&game.name, title);
            if score < 0.5 {
                return None;
            }
            Some((score, item["id"].as_u64().unwrap_or(0)))
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let (_, id) = best.ok_or(ProviderError::NotFound)?;

    let art_url = format!(
        "https://api.thegamesdb.net/v1/Games/Images?apikey={}&game_id={}&types=boxart",
        cfg.api_key.trim(),
        id
    );
    let mut art_response = http
        .get(&art_url)
        .call()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let art = body_json(art_response.body_mut())?;
    let base = art["data"]["base_url"]["boxart"]["original"]
        .as_str()
        .unwrap_or("https://cdn.thegamesdb.net/images/original/boxart/");
    let image = art["data"]["images"]
        .as_array()
        .and_then(|images| {
            images
                .iter()
                .find(|img| img["side"].as_str() == Some("front"))
                .or_else(|| images.first())
        })
        .and_then(|img| img["filename"].as_str())
        .ok_or(ProviderError::NotFound)?;
    Ok(Some(CoverCandidate {
        url: format!("{base}{image}"),
        provider: ProviderKind::TheGamesDb,
        resource_id: id.to_string(),
        title: game.name.clone(),
        width: 0,
        height: 0,
    }))
}

fn fetch_mobygames(
    game: &Game,
    cfg: &ProviderConfig,
) -> Result<Option<CoverCandidate>, ProviderError> {
    let http = agent();
    let url = format!(
        "https://api.mobygames.com/v1/games?api_key={}&title={}&limit=8",
        cfg.api_key.trim(),
        crate::util::url_escape(&game.name)
    );
    let mut response = http
        .get(&url)
        .call()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let data = body_json(response.body_mut())?;
    let games = data["games"]
        .as_array()
        .ok_or_else(|| ProviderError::InvalidResponse("games".into()))?;
    let best = games
        .iter()
        .filter_map(|item| {
            let title = item["title"].as_str()?;
            let score = name_score(&game.name, title);
            if score < 0.5 {
                return None;
            }
            let covers = item.get("cover_group")?.get("cover")?.as_array()?;
            let image = covers.first()?.get("image")?.as_str()?.to_string();
            Some((score, title.to_string(), image, item["game_id"].to_string()))
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let (_, title, image, id) = best.ok_or(ProviderError::NotFound)?;
    Ok(Some(CoverCandidate {
        url: image,
        provider: ProviderKind::MobyGames,
        resource_id: id,
        title,
        width: 0,
        height: 0,
    }))
}

fn fetch_screenscraper(
    game: &Game,
    cfg: &ProviderConfig,
) -> Result<Option<CoverCandidate>, ProviderError> {
    let http = agent();
    let url = format!(
        "https://www.screenscraper.fr/api2/jeuInfos.php?devid=launcherx&devpassword={}&softname=launcherx&output=json&ssid={}&sspassword={}&systemeid=1&jeu={}",
        crate::util::url_escape(cfg.password.trim()),
        crate::util::url_escape(cfg.username.trim()),
        crate::util::url_escape(cfg.password.trim()),
        crate::util::url_escape(&game.name)
    );
    let mut response = http
        .get(&url)
        .call()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let data = body_json(response.body_mut())?;
    let medias = data["data"]["medias"]
        .as_array()
        .ok_or_else(|| ProviderError::InvalidResponse("medias".into()))?;
    let image = medias
        .iter()
        .find(|media| media["type"].as_str() == Some("box-2D"))
        .and_then(|media| media["url"].as_str())
        .ok_or(ProviderError::NotFound)?;
    Ok(Some(CoverCandidate {
        url: image.to_string(),
        provider: ProviderKind::ScreenScraper,
        resource_id: game.id.clone(),
        title: game.name.clone(),
        width: 0,
        height: 0,
    }))
}

/// Tries providers in order, stopping at the first usable cover.
pub fn fetch_with_fallback(
    game: &Game,
    configs: &[ProviderConfig],
    fallback: bool,
) -> Option<CoverCandidate> {
    for cfg in configs {
        if !cfg.enabled || !cfg.has_credentials() {
            continue;
        }
        match fetch(cfg.kind, game, cfg) {
            Ok(Some(candidate)) => return Some(candidate),
            Ok(None) => {}
            Err(error) => tracing::warn!("{}: {error}", cfg.kind.label()),
        }
        if !fallback {
            break;
        }
    }
    None
}

/// Verifies that a provider is reachable (used by the "test connection" UI).
pub fn test_connection(cfg: &ProviderConfig) -> Result<(), ProviderError> {
    if !cfg.has_credentials() {
        return Err(ProviderError::NotConfigured(cfg.kind));
    }
    match cfg.kind {
        ProviderKind::Igdb => {
            let token_url = format!(
                "https://id.twitch.tv/oauth2/token?client_id={}&client_secret={}&grant_type=client_credentials",
                cfg.client_id.trim(),
                cfg.client_secret.trim()
            );
            let mut response = agent()
                .post(&token_url)
                .send_empty()
                .map_err(|error| ProviderError::Request(error.to_string()))?;
            body_json(response.body_mut())?;
            Ok(())
        }
        ProviderKind::LaunchBox => {
            let mut response = agent()
                .get("https://gamesdb.launchbox-app.com/games/search?game=test")
                .call()
                .map_err(|error| ProviderError::Request(error.to_string()))?;
            body_json(response.body_mut())?;
            Ok(())
        }
        _ => {
            let probe = match cfg.kind {
                ProviderKind::Rawg => format!(
                    "https://api.rawg.io/api/games?key={}&page_size=1",
                    cfg.api_key.trim()
                ),
                ProviderKind::SteamGridDb => {
                    "https://www.steamgriddb.com/api/v2/search/autocomplete/test".to_string()
                }
                ProviderKind::TheGamesDb => format!(
                    "https://api.thegamesdb.net/v1/Games/ByGameName?apikey={}&name=test",
                    cfg.api_key.trim()
                ),
                ProviderKind::MobyGames => format!(
                    "https://api.mobygames.com/v1/games?api_key={}&limit=1",
                    cfg.api_key.trim()
                ),
                ProviderKind::ScreenScraper => {
                    "https://www.screenscraper.fr/api2/jeuInfos.php?devid=launcherx&devpassword=&softname=launcherx&output=json&ssid=&sspassword=&systemeid=1&jeu=test"
                        .to_string()
                }
                ProviderKind::Igdb | ProviderKind::LaunchBox => unreachable!(),
            };
            let mut response = agent()
                .get(&probe)
                .call()
                .map_err(|error| ProviderError::Request(error.to_string()))?;
            body_json(response.body_mut())?;
            Ok(())
        }
    }
}

/// Downloads a candidate to the local cover cache. Reuses `covers::save_cover`
/// so naming and atomic writes stay consistent with the rest of the app.
pub fn download_candidate(
    candidate: &CoverCandidate,
    game: &Game,
    dirs: &crate::paths::AppDirs,
) -> Result<std::path::PathBuf, ProviderError> {
    let http = agent();
    let mut response = http
        .get(&candidate.url)
        .call()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    if response.status().as_u16() >= 400 {
        return Err(ProviderError::Request(format!(
            "HTTP {}",
            response.status().as_u16()
        )));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(80 * 1024 * 1024)
        .read_to_vec()
        .map_err(|error| ProviderError::Request(error.to_string()))?;
    let ext = if candidate.url.to_ascii_lowercase().contains("webp") {
        "webp"
    } else if candidate.url.to_ascii_lowercase().contains("png") {
        "png"
    } else {
        "jpg"
    };
    covers::save_cover(
        &dirs.covers_dir(),
        &game.id,
        GridType::Static,
        &candidate.url,
        &format!("image/{ext}"),
        &bytes,
    )
    .map_err(|error| ProviderError::Request(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_order_starts_with_sgdb() {
        let configs = default_configs();
        assert_eq!(configs.len(), 7);
        assert_eq!(configs[0].kind, ProviderKind::SteamGridDb);
        assert_eq!(configs[1].kind, ProviderKind::Igdb);
        assert_eq!(configs[2].kind, ProviderKind::Rawg);
    }

    #[test]
    fn name_matching_avoids_wrong_games() {
        assert!(name_score("Rocket League", "Rocket League") > 0.9);
        assert!(name_score("Rocket League", "Rocket League 2") < 0.9);
        assert!(name_score("Assassin's Creed", "Assassin's Creed Odyssey") < 0.9);
    }
}
