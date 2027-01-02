//! Which profile and live lighting belong to which app, and when to switch.

use crate::draft::EffectColor;
use std::{fs, io, path::PathBuf};

const FILE: &str = "auto-switch.txt";
const HEADER: &str = "F75 HE auto profiles";
/// How many recently used apps are offered.
const RECENT: usize = 12;

/// Live lighting for an app. Nothing of it is stored on the keyboard.
#[derive(Clone, Debug, PartialEq)]
pub enum Light {
    /// No live effect.
    Off,
    Ripple(EffectColor),
    Music(EffectColor),
    Screen,
    /// File name in the GIF library.
    Gif(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    /// File name of the program, such as `game.exe`.
    pub app: String,
    /// `None` until the user chooses one. Nothing is switched then.
    pub profile: Option<String>,
    /// `None` shows what the user had chosen without rules.
    pub light: Option<Light>,
}

/// What the user set up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub on: bool,
    /// For every app without a rule. `None` leaves the keyboard as it is.
    pub others: Option<String>,
    pub others_light: Option<Light>,
    pub apps: Vec<Rule>,
}

pub struct AutoProfiles {
    folder: PathBuf,
    pub rules: Rules,
    /// Apps used since the start, newest first.
    pub recent: Vec<String>,
    /// The last profile that was switched on automatically.
    current: Option<String>,
    /// The profile to switch to as soon as the keyboard is free.
    pub waiting: Option<String>,
    /// The lighting of the app in front, until the keyboard is free to show it.
    pub waiting_light: Option<Option<Light>>,
}

impl Light {
    fn to_text(&self) -> String {
        let color = |color: &EffectColor| match color {
            EffectColor::Multicolor => "multicolor".into(),
            EffectColor::One([red, green, blue]) => format!("{red:02x}{green:02x}{blue:02x}"),
        };
        match self {
            Light::Off => "off".into(),
            Light::Ripple(one) => format!("ripple {}", color(one)),
            Light::Music(one) => format!("music {}", color(one)),
            Light::Screen => "screen".into(),
            Light::Gif(name) => format!("gif {name}"),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        let color = |text: &str| {
            if text == "multicolor" {
                return Some(EffectColor::Multicolor);
            }
            let number = u32::from_str_radix(text, 16).ok()?;
            let [0, red, green, blue] = number.to_be_bytes() else {
                return None;
            };
            Some(EffectColor::One([red, green, blue]))
        };
        Some(match text.split_once(' ').unwrap_or((text, "")) {
            ("off", "") => Light::Off,
            ("screen", "") => Light::Screen,
            ("ripple", one) => Light::Ripple(color(one)?),
            ("music", one) => Light::Music(color(one)?),
            ("gif", name) if !name.is_empty() => Light::Gif(name.into()),
            _ => return None,
        })
    }
}

impl Rules {
    fn find(&self, app: &str) -> Option<&Rule> {
        self.apps
            .iter()
            .find(|rule| rule.app.eq_ignore_ascii_case(app))
    }

    fn profile_for(&self, app: &str) -> Option<&String> {
        match self.find(app) {
            Some(rule) => rule.profile.as_ref(),
            None => self.others.as_ref(),
        }
    }

    fn light_for(&self, app: &str) -> Option<&Light> {
        match self.find(app) {
            Some(rule) => rule.light.as_ref(),
            None => self.others_light.as_ref(),
        }
    }

    /// One line each, with tabs between the parts. No file name can contain a tab.
    fn to_text(&self) -> String {
        let state = if self.on { "on" } else { "off" };
        let others = self.others.as_deref().unwrap_or_default();
        let light = |light: &Option<Light>| light.as_ref().map(Light::to_text).unwrap_or_default();
        let others_light = light(&self.others_light);
        let mut text = format!("{HEADER}\t{state}\t{others}\t{others_light}\n");
        for rule in &self.apps {
            let profile = rule.profile.as_deref().unwrap_or_default();
            text += &format!("{}\t{profile}\t{}\n", rule.app, light(&rule.light));
        }
        text
    }

    /// `None` if the text is not ours.
    fn parse(text: &str) -> Option<Self> {
        let profile = |name: &str| (!name.is_empty()).then(|| name.to_owned());
        // Missing in files from before there was lighting for apps.
        let light = |text: Option<&str>| match text {
            None | Some("") => Some(None),
            Some(text) => Light::parse(text).map(Some),
        };
        let mut lines = text.lines();
        let mut first = lines.next()?.split('\t');
        if first.next()? != HEADER {
            return None;
        }
        Some(Self {
            on: first.next()? == "on",
            others: profile(first.next()?),
            others_light: light(first.next())?,
            apps: lines
                .map(|line| {
                    let mut parts = line.split('\t');
                    Some(Rule {
                        app: parts.next()?.to_owned(),
                        profile: profile(parts.next()?),
                        light: light(parts.next())?,
                    })
                })
                .collect::<Option<_>>()?,
        })
    }
}

impl AutoProfiles {
    /// Starts switched off if nothing usable was saved in `folder`.
    pub fn load(folder: PathBuf) -> Self {
        let text = fs::read_to_string(folder.join(FILE)).unwrap_or_default();
        Self {
            folder,
            rules: Rules::parse(&text).unwrap_or_default(),
            recent: Vec::new(),
            current: None,
            waiting: None,
            waiting_light: None,
        }
    }

    /// Takes over and saves changed rules.
    pub fn change(&mut self, rules: Rules) -> io::Result<()> {
        if rules.on != self.rules.on {
            self.current = None;
            self.waiting = None;
            // Ends the lighting of a rule, if there is any.
            self.waiting_light = Some(None);
        }
        self.rules = rules;
        fs::create_dir_all(&self.folder)?;
        fs::write(self.folder.join(FILE), self.rules.to_text())
    }

    /// Whether the rules switch to this profile.
    pub fn uses(&self, profile: &str) -> bool {
        let rules = self.rules.apps.iter().map(|rule| &rule.profile);
        rules
            .chain([&self.rules.others])
            .any(|name| name.as_deref() == Some(profile))
    }

    /// Takes a deleted profile out of the rules, so that no switch can look for it.
    pub fn forget(&mut self, profile: &str) -> io::Result<()> {
        if !self.uses(profile) {
            return Ok(());
        }
        self.waiting.take_if(|name| name == profile);
        let mut rules = self.rules.clone();
        rules.others.take_if(|name| name == profile);
        for rule in &mut rules.apps {
            rule.profile.take_if(|name| name == profile);
        }
        self.change(rules)
    }

    pub fn has_rule(&self, app: &str) -> bool {
        self.rules.find(app).is_some()
    }

    /// Call when the user has settled in an app.
    pub fn entered(&mut self, app: String) {
        self.waiting = None;
        if self.rules.on
            && let Some(wanted) = self.rules.profile_for(&app)
            && self.current.as_ref() != Some(wanted)
        {
            self.waiting = Some(wanted.clone());
        }
        if self.rules.on {
            self.waiting_light = Some(self.rules.light_for(&app).cloned());
        }
        self.recent.retain(|name| !name.eq_ignore_ascii_case(&app));
        self.recent.insert(0, app);
        self.recent.truncate(RECENT);
    }

    /// Call when a switch worked.
    pub fn switched(&mut self, profile: String) {
        self.current = Some(profile);
    }

    /// Call when a switch failed. Trying again could write over and over.
    pub fn failed(&mut self) -> io::Result<()> {
        self.change(Rules {
            on: false,
            ..self.rules.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        let rule = |app: &str, profile: Option<&str>| Rule {
            app: app.into(),
            profile: profile.map(Into::into),
            light: None,
        };
        Rules {
            on: true,
            others: Some("Typing".into()),
            others_light: None,
            apps: vec![rule("Game.exe", Some("Fast")), rule("new.exe", None)],
        }
    }

    #[test]
    fn switches_only_when_the_profile_differs() {
        let dir = tempfile::tempdir().unwrap();
        let mut auto = AutoProfiles::load(dir.path().into());
        auto.change(rules()).unwrap();
        let mut enter = |app: &str| {
            auto.entered(app.into());
            let wanted = auto.waiting.take();
            if let Some(profile) = wanted.clone() {
                auto.switched(profile);
            }
            wanted
        };
        assert_eq!(enter("game.EXE").as_deref(), Some("Fast"));
        assert_eq!(enter("game.exe"), None, "already on");
        assert_eq!(enter("new.exe"), None, "no profile chosen yet");
        assert_eq!(enter("chat.exe").as_deref(), Some("Typing"));
        assert_eq!(enter("mail.exe"), None, "same profile");
        assert_eq!(enter("game.exe").as_deref(), Some("Fast"));
    }

    #[test]
    fn leaving_before_the_switch_cancels_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut auto = AutoProfiles::load(dir.path().into());
        auto.change(rules()).unwrap();
        auto.switched("Typing".into());
        auto.entered("game.exe".into());
        auto.entered("chat.exe".into());
        assert_eq!(auto.waiting, None);
    }

    #[test]
    fn nothing_switches_while_off() {
        let dir = tempfile::tempdir().unwrap();
        let mut auto = AutoProfiles::load(dir.path().into());
        auto.change(rules()).unwrap();
        auto.failed().unwrap();
        auto.entered("game.exe".into());
        assert_eq!(auto.waiting, None);
        assert_eq!(auto.recent, ["game.exe"]);
    }

    #[test]
    fn every_light_is_kept_and_older_files_have_none() {
        let red = EffectColor::One([255, 0, 16]);
        let lights = [
            Light::Off,
            Light::Ripple(EffectColor::Multicolor),
            Light::Ripple(red),
            Light::Music(red),
            Light::Screen,
            Light::Gif("my cat (2).gif".into()),
        ];
        for light in lights {
            let mut wanted = rules();
            wanted.others_light = Some(light.clone());
            wanted.apps[1].light = Some(light);
            assert_eq!(Rules::parse(&wanted.to_text()), Some(wanted));
        }
        let old = "F75 HE auto profiles\ton\tTyping\nGame.exe\tFast\nnew.exe\t\n";
        assert_eq!(Rules::parse(old), Some(rules()));
        let bad = "F75 HE auto profiles\ton\t\tripple 12345678\n";
        assert_eq!(Rules::parse(bad), None);
    }

    #[test]
    fn rules_are_kept_and_a_damaged_file_means_off() {
        let dir = tempfile::tempdir().unwrap();
        let load = || AutoProfiles::load(dir.path().into()).rules;
        assert_eq!(load(), Rules::default());
        let mut auto = AutoProfiles::load(dir.path().into());
        auto.change(rules()).unwrap();
        assert_eq!(load(), rules());
        for bad in [
            "",
            "on",
            "other\ton\t",
            "F75 HE auto profiles\ton\t\nno tab",
        ] {
            fs::write(dir.path().join(FILE), bad).unwrap();
            assert_eq!(load(), Rules::default(), "{bad:?}");
        }
    }
}
