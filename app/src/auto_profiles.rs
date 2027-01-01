//! Which profile belongs to which app, and when to switch.

use std::{fs, io, path::PathBuf};

const FILE: &str = "auto-switch.txt";
const HEADER: &str = "F75 HE auto profiles";
/// How many recently used apps are offered.
const RECENT: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    /// File name of the program, such as `game.exe`.
    pub app: String,
    /// `None` until the user chooses one. Nothing is switched then.
    pub profile: Option<String>,
}

/// What the user set up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub on: bool,
    /// For every app without a rule. `None` leaves the keyboard as it is.
    pub others: Option<String>,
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

    /// One line each, with tabs between the parts. Neither names of programs nor of
    /// profiles can contain a tab.
    fn to_text(&self) -> String {
        let state = if self.on { "on" } else { "off" };
        let others = self.others.as_deref().unwrap_or_default();
        let mut text = format!("{HEADER}\t{state}\t{others}\n");
        for rule in &self.apps {
            let profile = rule.profile.as_deref().unwrap_or_default();
            text += &format!("{}\t{profile}\n", rule.app);
        }
        text
    }

    /// `None` if the text is not ours.
    fn parse(text: &str) -> Option<Self> {
        let profile = |name: &str| (!name.is_empty()).then(|| name.to_owned());
        let mut lines = text.lines();
        let mut first = lines.next()?.split('\t');
        if first.next()? != HEADER {
            return None;
        }
        Some(Self {
            on: first.next()? == "on",
            others: profile(first.next()?),
            apps: lines
                .map(|line| {
                    let (app, name) = line.split_once('\t')?;
                    Some(Rule {
                        app: app.to_owned(),
                        profile: profile(name),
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
        }
    }

    /// Takes over and saves changed rules.
    pub fn change(&mut self, rules: Rules) -> io::Result<()> {
        if rules.on != self.rules.on {
            self.current = None;
            self.waiting = None;
        }
        self.rules = rules;
        fs::create_dir_all(&self.folder)?;
        fs::write(self.folder.join(FILE), self.rules.to_text())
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
        };
        Rules {
            on: true,
            others: Some("Typing".into()),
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
