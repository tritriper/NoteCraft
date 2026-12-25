//! What one person chose for this app, kept between launches in the settings folder of the
//! platform, never in the workspace (file-format §3.1).

use craft_settings::{Location, Settings, SettingsStore};
use serde::{Deserialize, Serialize};

use crate::app::tr;
use crate::theme::{KeepTheme, ThemeChoice};

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
struct Prefs {
    /// A name `ui.setTheme` takes; any other is "system".
    theme: String,
}

impl Settings for Prefs {
    const APP_ID: &'static str = "notecraft";
    const SCHEMA_VERSION: u32 = 1;
}

/// The kept choices, and how to keep others.
pub struct Kept {
    pub theme: ThemeChoice,
    pub keep: KeepTheme,
    /// What to tell the person of a settings file that could not be used.
    pub problem: Option<String>,
}

/// Reads the settings; whatever is wrong with the file, the app starts.
pub fn open(location: Location) -> Kept {
    let (mut store, report) = SettingsStore::<Prefs>::open(location);
    let theme = ThemeChoice::named(&store.get().theme).unwrap_or_default();
    let problem = report.has_problems().then(|| match &report.broken_moved_to {
        Some(to) => format!("{}: {}", tr("The settings file could not be read. The usual settings are used, and the file is kept as"), to.display()),
        None => tr("Some settings could not be read. The usual ones are used.").to_owned(),
    });
    let keep = move |theme: ThemeChoice| {
        store.update(|p| theme.name().clone_into(&mut p.theme));
        if store.is_read_only() || !store.is_persistent() {
            return Err(tr("the settings folder cannot be written").to_owned());
        }
        store.flush().map_err(|e| e.to_string())
    };
    Kept { theme, keep: Box::new(keep), problem }
}
