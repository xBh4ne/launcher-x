// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal UI localization (English and Italian).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    It,
}

impl Lang {
    pub fn from_code(code: &str) -> Lang {
        let code = code.trim().to_ascii_lowercase();
        let language = code
            .split(['_', '.', '-', '@'])
            .next()
            .unwrap_or("")
            .to_string();
        if language == "it" { Lang::It } else { Lang::En }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::It => "it",
        }
    }
}

/// Detects the language from the process environment.
pub fn detect() -> Lang {
    for var in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(var)
            && !value.is_empty()
            && !value.eq_ignore_ascii_case("c")
            && !value.eq_ignore_ascii_case("posix")
        {
            return Lang::from_code(&value);
        }
    }
    Lang::En
}

/// Resolves the effective language: an explicit setting wins, otherwise the
/// system locale, with English as the final fallback.
pub fn resolve(settings_language: Option<&str>) -> Lang {
    settings_language
        .map(Lang::from_code)
        .unwrap_or_else(detect)
}

/// Translates a UI string. Unknown keys fall back to English.
pub fn tr(lang: Lang, key: &str) -> &'static str {
    use Lang::*;
    match key {
        // Sidebar categories.
        "all_games" => match lang {
            En => "All games",
            It => "Tutti i giochi",
        },
        "steam" => match lang {
            En => "Steam",
            It => "Steam",
        },
        "epic" => match lang {
            En => "Epic Games",
            It => "Epic Games",
        },
        "local" => match lang {
            En => "Local games",
            It => "Giochi locali",
        },
        "online_fix" => match lang {
            En => "Online-fix",
            It => "Online-fix",
        },

        // Header / toolbar.
        "categories" => match lang {
            En => "Categories",
            It => "Categorie",
        },
        "search_games" => match lang {
            En => "Search games",
            It => "Cerca giochi",
        },
        "toggle_categories" => match lang {
            En => "Toggle categories",
            It => "Mostra/nascondi categorie",
        },
        "add_folder" => match lang {
            En => "Add a folder of games",
            It => "Aggiungi una cartella di giochi",
        },
        "rescan" => match lang {
            En => "Rescan installed games",
            It => "Riscansiona i giochi installati",
        },
        "refresh_covers" => match lang {
            En => "Refresh all covers",
            It => "Aggiorna tutte le copertine",
        },
        "grid_view" => match lang {
            En => "Grid view",
            It => "Vista griglia",
        },
        "list_view" => match lang {
            En => "List view",
            It => "Vista elenco",
        },
        "main_menu" => match lang {
            En => "Main menu",
            It => "Menu principale",
        },
        "preferences" => match lang {
            En => "Preferences",
            It => "Preferenze",
        },
        "about" => match lang {
            En => "About Launcher X",
            It => "Informazioni su Launcher X",
        },
        "quit" => match lang {
            En => "Quit",
            It => "Esci",
        },

        // Grid / list.
        "no_games" => match lang {
            En => "No games to show",
            It => "Nessun gioco da mostrare",
        },
        "no_games_desc" => match lang {
            En => "Add a folder of games or rescan your Steam and Epic libraries.",
            It => "Aggiungi una cartella di giochi o riscansiona le librerie Steam ed Epic.",
        },
        "no_matches" => match lang {
            En => "No matches",
            It => "Nessun risultato",
        },
        "tile_tooltip" => match lang {
            En => "Left click: play · Right click: edit",
            It => "Clic sinistro: avvia · Clic destro: modifica",
        },
        "edit_game" => match lang {
            En => "Edit game",
            It => "Modifica gioco",
        },
        "play" => match lang {
            En => "Play",
            It => "Avvia",
        },
        "launching" => match lang {
            En => "Launching…",
            It => "Avvio in corso…",
        },

        // Game editor.
        "game" => match lang {
            En => "Game",
            It => "Gioco",
        },
        "name" => match lang {
            En => "Name",
            It => "Nome",
        },
        "executable" => match lang {
            En => "Executable",
            It => "Eseguibile",
        },
        "choose" => match lang {
            En => "Choose…",
            It => "Scegli…",
        },
        "not_set" => match lang {
            En => "Not set",
            It => "Non impostato",
        },
        "arguments" => match lang {
            En => "Arguments",
            It => "Argomenti",
        },
        "working_directory" => match lang {
            En => "Working directory",
            It => "Cartella di lavoro",
        },
        "executable_directory" => match lang {
            En => "Executable directory",
            It => "Cartella dell'eseguibile",
        },
        "launch_with" => match lang {
            En => "Launch with",
            It => "Avvia con",
        },
        "command_preview" => match lang {
            En => "Command preview",
            It => "Anteprima comando",
        },
        "proton_and_wine" => match lang {
            En => "Proton and Wine",
            It => "Proton e Wine",
        },
        "proton_version" => match lang {
            En => "Proton version",
            It => "Versione di Proton",
        },
        "auto_detect" => match lang {
            En => "Auto (detect best available)",
            It => "Auto (rileva il migliore)",
        },
        "wineprefix" => match lang {
            En => "WINEPREFIX",
            It => "WINEPREFIX",
        },
        "automatic_per_game" => match lang {
            En => "Automatic (per game)",
            It => "Automatica (per gioco)",
        },
        "environment_variables" => match lang {
            En => "Environment variables",
            It => "Variabili d'ambiente",
        },
        "extra_winedlloverrides" => match lang {
            En => "Extra WINEDLLOVERRIDES",
            It => "WINEDLLOVERRIDES extra",
        },
        "online_fix_desc" => match lang {
            En => "DLL overrides are detected again on every launch",
            It => "Gli override DLL vengono rilevati a ogni avvio",
        },
        "enable_online_fix" => match lang {
            En => "Enable online-fix support",
            It => "Abilita supporto online-fix",
        },
        "enable_online_fix_sub" => match lang {
            En => "Launch outside the store client with native DLL overrides",
            It => "Avvia fuori dal client dello store con override DLL nativi",
        },
        "detected_files" => match lang {
            En => "Detected files",
            It => "File rilevati",
        },
        "no_fix_files" => match lang {
            En => "No online-fix files detected",
            It => "Nessun file online-fix rilevato",
        },
        "cover" => match lang {
            En => "Cover",
            It => "Copertina",
        },
        "cover_art" => match lang {
            En => "Cover art",
            It => "Copertina",
        },
        "none" => match lang {
            En => "None",
            It => "Nessuna",
        },
        "browse_covers" => match lang {
            En => "Browse covers…",
            It => "Sfoglia copertine…",
        },
        "actions" => match lang {
            En => "Actions",
            It => "Azioni",
        },
        "open_game_folder" => match lang {
            En => "Open game folder",
            It => "Apri cartella del gioco",
        },
        "open" => match lang {
            En => "Open",
            It => "Apri",
        },
        "remove_from_library" => match lang {
            En => "Remove from library",
            It => "Rimuovi dalla libreria",
        },
        "remove_from_library_sub" => match lang {
            En => "The game files are not deleted",
            It => "I file del gioco non vengono eliminati",
        },
        "remove" => match lang {
            En => "Remove",
            It => "Rimuovi",
        },
        "remove_game_q" => match lang {
            En => "Remove game?",
            It => "Rimuovere il gioco?",
        },
        "cancel" => match lang {
            En => "Cancel",
            It => "Annulla",
        },

        // Cover picker.
        "choose_a_cover" => match lang {
            En => "Choose a cover",
            It => "Scegli una copertina",
        },
        "search_steamgriddb" => match lang {
            En => "Search SteamGridDB",
            It => "Cerca su SteamGridDB",
        },
        "static" => match lang {
            En => "Static",
            It => "Statica",
        },
        "animated" => match lang {
            En => "Animated",
            It => "Animata",
        },
        "set_api_key_first" => match lang {
            En => "Set a SteamGridDB API key in Preferences first",
            It => "Imposta prima una chiave API SteamGridDB nelle Preferenze",
        },
        "downloading_cover" => match lang {
            En => "Downloading cover…",
            It => "Scaricamento copertina…",
        },

        // Preferences.
        "engine" => match lang {
            En => "Engine",
            It => "Motore",
        },
        "engine_desc" => match lang {
            En => "Proton is shared by all Windows games unless overridden per game",
            It => "Proton è condiviso da tutti i giochi Windows salvo override per gioco",
        },
        "global_proton" => match lang {
            En => "Global Proton",
            It => "Proton globale",
        },
        "umu_run_path" => match lang {
            En => "umu-run executable path",
            It => "Percorso eseguibile umu-run",
        },
        "steam_path" => match lang {
            En => "steam executable path",
            It => "Percorso eseguibile steam",
        },
        "global_env" => match lang {
            En => "Global environment variables",
            It => "Variabili d'ambiente globali",
        },
        "game_folders" => match lang {
            En => "Game folders",
            It => "Cartelle dei giochi",
        },
        "game_folders_desc" => match lang {
            En => "Each subfolder of these folders is imported as a game",
            It => "Ogni sottocartella di queste cartelle viene importata come gioco",
        },
        "local_games" => match lang {
            En => "Local games",
            It => "Giochi locali",
        },
        "local_games_desc" => match lang {
            En => "WINEPREFIX parent folder used only by games imported from folders",
            It => "Cartella padre dei WINEPREFIX usata solo dai giochi importati dalle cartelle",
        },
        "prefix_folder" => match lang {
            En => "Prefix folder",
            It => "Cartella dei prefissi",
        },
        "default_prefix" => match lang {
            En => "Default: ~/.local/share/launcher-x/prefixes",
            It => "Predefinita: ~/.local/share/launcher-x/prefixes",
        },
        "reset" => match lang {
            En => "Reset",
            It => "Ripristina",
        },
        "sources" => match lang {
            En => "Sources",
            It => "Origini",
        },
        "scan_steam" => match lang {
            En => "Scan Steam",
            It => "Scansiona Steam",
        },
        "scan_epic" => match lang {
            En => "Scan Epic Games",
            It => "Scansiona Epic Games",
        },
        "scan_folders" => match lang {
            En => "Scan game folders",
            It => "Scansiona cartelle dei giochi",
        },
        "epic_games" => match lang {
            En => "Epic games",
            It => "Giochi Epic",
        },
        "online_fix_group_desc" => match lang {
            En => "Behaviour is based on onlinefix-linux by ZzEdovec",
            It => "Comportamento basato su onlinefix-linux di ZzEdovec",
        },
        "start_steam_for_fix" => match lang {
            En => "Start Steam for online-fix games",
            It => "Avvia Steam per i giochi online-fix",
        },
        "start_steam_for_fix_sub" => match lang {
            En => "Some fixes expect a running Steam client",
            It => "Alcune fix richiedono Steam in esecuzione",
        },
        "steam_overlay" => match lang {
            En => "Steam overlay for online-fix games",
            It => "Overlay Steam per i giochi online-fix",
        },
        "steam_overlay_sub" => match lang {
            En => "Enabled by default, using the fake app id from the fix",
            It => "Abilitato per impostazione predefinita, usando l'app id falso della fix",
        },
        "steam_runtime" => match lang {
            En => "Steam runtime for online-fix games",
            It => "Runtime Steam per i giochi online-fix",
        },
        "steam_runtime_sub" => match lang {
            En => "Wrap Proton with the matching SteamLinuxRuntime when available",
            It => "Avvolgi Proton con lo SteamLinuxRuntime corrispondente quando disponibile",
        },
        "covers_group" => match lang {
            En => "Covers",
            It => "Copertine",
        },
        "covers_group_desc" => match lang {
            En => "SteamGridDB API keys are saved only in the local config file",
            It => {
                "Le chiavi API SteamGridDB vengono salvate solo nel file di configurazione locale"
            }
        },
        "animated_covers" => match lang {
            En => "Animated covers",
            It => "Copertine animate",
        },
        "animated_covers_sub" => match lang {
            En => "Use animated grids when available (WebP/APNG)",
            It => "Usa griglie animate quando disponibili (WebP/APNG)",
        },
        "sgdb_key" => match lang {
            En => "SteamGridDB API key (local only)",
            It => "Chiave API SteamGridDB (solo locale)",
        },
        "cover_size" => match lang {
            En => "Cover size",
            It => "Dimensione copertine",
        },
        "cover_size_sub" => match lang {
            En => "Changes the size of covers in the grid and list",
            It => "Cambia la dimensione delle copertine in griglia ed elenco",
        },
        "language" => match lang {
            En => "Language",
            It => "Lingua",
        },
        "language_sub" => match lang {
            En => "Follows the system language by default",
            It => "Segue la lingua di sistema per impostazione predefinita",
        },
        "system_default" => match lang {
            En => "System default",
            It => "Predefinita di sistema",
        },
        "english" => match lang {
            En => "English",
            It => "Inglese",
        },
        "italian" => match lang {
            En => "Italian",
            It => "Italiano",
        },
        "games_folder" => match lang {
            En => "Games folder",
            It => "Cartella dei giochi",
        },
        "remove_folder" => match lang {
            En => "Remove folder",
            It => "Rimuovi cartella",
        },

        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_language_codes() {
        assert_eq!(Lang::from_code("it"), Lang::It);
        assert_eq!(Lang::from_code("it_IT.UTF-8"), Lang::It);
        assert_eq!(Lang::from_code("en_US"), Lang::En);
        assert_eq!(Lang::from_code("de"), Lang::En);
    }
}
