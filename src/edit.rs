//! Changing `config.toml` from the command line (`seat add`, `link`, `unlink`, `pin`), keeping the user's
//! comments and layout. Every change is checked by loading the result before it is written.

use crate::config::Config;
use crate::folders::key_string;
use crate::paths;
use anyhow::{Context, Result, bail};
use std::path::Path;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

/// A JSON value as a TOML value (objects become inline tables; null becomes an empty string).
pub fn json_to_toml(v: &serde_json::Value) -> toml_edit::Value {
    use serde_json::Value as J;
    match v {
        J::Null => "".into(),
        J::Bool(b) => (*b).into(),
        J::Number(n) => n
            .as_i64()
            .map(toml_edit::Value::from)
            .unwrap_or_else(|| n.as_f64().unwrap_or_default().into()),
        J::String(s) => s.as_str().into(),
        J::Array(a) => a
            .iter()
            .map(json_to_toml)
            .collect::<toml_edit::Array>()
            .into(),
        J::Object(o) => {
            let mut t = toml_edit::InlineTable::new();
            for (k, v) in o {
                t.insert(k, json_to_toml(v));
            }
            t.into()
        }
    }
}

#[derive(Clone)]
pub struct ConfigFile {
    path: std::path::PathBuf,
    doc: DocumentMut,
    /// The file's text as last read or written here; `None` when there was no file.
    read: Option<String>,
    /// A list of entries written inline that can't become tables without losing something: nothing is written then.
    inline: Option<String>,
    prepared: Prepared,
}

/// The write [`ConfigFile::ready`] prepared: the lock, the new file under another name, and its text.
struct Prepared(Option<(crate::store::Lock, crate::store::Staged, String)>);

impl Clone for Prepared {
    /// A copy has to prepare its own.
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl ConfigFile {
    /// The config file at its usual place; an empty one if it doesn't exist yet.
    pub fn open() -> Result<Self> {
        Self::open_at(&paths::config_file())
    }

    pub fn open_at(path: &Path) -> Result<Self> {
        let read = crate::store::read_text(path)?;
        let doc = read
            .as_deref()
            .unwrap_or_default()
            .parse::<DocumentMut>()
            .with_context(|| format!("parsing {}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            doc,
            read,
            inline: None,
            prepared: Prepared(None),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The same file, read again (after something else changed it).
    pub fn reopen(&self) -> Result<Self> {
        Self::open_at(&self.path)
    }

    /// The config as it would be after the pending changes.
    pub fn config(&self) -> Result<Config> {
        Config::parse(&self.doc.to_string())
    }

    /// Everything that can refuse the write, and the new file written beside the config: for what must not go before the
    /// config is known to take the change. All that is left for [`Self::save`] is to put it in place. The config stays
    /// locked until then.
    pub fn ready(&mut self) -> Result<()> {
        self.prepared = Prepared(None);
        if let Some(key) = &self.inline {
            bail!(
                crate::error::UserError::new(format!(
                    "`{key} = [...]` in {} has comments in it that would be lost, so nothing was written",
                    self.path.display()
                ))
                .resolution(format!("Write each entry as a [[{key}]] table, then run it again"))
            );
        }
        self.config()
            .context("the change would make the config invalid")?;
        let held = crate::store::lock(&self.path)?;
        self.as_read()?;
        if std::fs::metadata(&self.path).is_ok_and(|m| m.permissions().readonly()) {
            bail!(
                crate::error::UserError::new(format!(
                    "{} is read-only, so nothing was written",
                    self.path.display()
                ))
                .resolution("Make it writable, then run it again")
            );
        }
        let text = self.doc.to_string();
        let staged = crate::store::stage(&self.path, &text)?;
        self.prepared = Prepared(Some((held, staged, text)));
        Ok(())
    }

    fn as_read(&self) -> Result<()> {
        if crate::store::read_text(&self.path)? != self.read {
            return Err(crate::error::UserError::new(format!(
                "{} changed since it was read, so nothing was written",
                self.path.display()
            ))
            .resolution("run it again: it will start from the file as it is now")
            .into());
        }
        Ok(())
    }

    /// Check, then write. Refused when the file is no longer the one that was read: someone else's change would
    /// be lost.
    pub fn save(&mut self) -> Result<()> {
        let now = self.doc.to_string();
        if !matches!(&self.prepared.0, Some((_, _, text)) if *text == now) {
            self.ready()?;
        }
        let (_held, staged, text) = self.prepared.0.take().expect("just prepared");
        // An editor knows nothing of the lock.
        self.as_read()?;
        staged.put()?;
        self.read = Some(text);
        Ok(())
    }

    /// The `[[key]]` tables. Entries written inline (`key = [{ ... }]`) become such tables.
    fn tables(&mut self, key: &str) -> &mut ArrayOfTables {
        if !self.doc.contains_array_of_tables(key) {
            let mut made = ArrayOfTables::new();
            if let Some((name, item)) = self.doc.as_table_mut().remove_entry(key) {
                let marks = |text: String| text.matches('#').count();
                let entries = item.as_array().map_or(0, |a| a.len());
                let before = marks(item.to_string());
                made = item.into_array_of_tables().unwrap_or_default();
                let after: usize = made.iter().map(|t| marks(t.to_string())).sum();
                if made.len() != entries || before != after {
                    self.inline.get_or_insert(key.to_string());
                }
                // What stands above it, comments included.
                if let Some(above) = name.leaf_decor().prefix().and_then(|p| p.as_str()) {
                    if let Some(first) = made.get_mut(0) {
                        first.decor_mut().set_prefix(above);
                    } else if above.contains('#') {
                        let end = self.doc.trailing().as_str().unwrap_or_default();
                        let end = format!("{end}{above}");
                        self.doc.set_trailing(end);
                    }
                }
            }
            self.doc.insert(key, Item::ArrayOfTables(made));
        }
        self.doc[key].as_array_of_tables_mut().expect("just made")
    }

    fn seat_table(&mut self, name: &str) -> Option<&mut Table> {
        self.tables("seat").iter_mut().find(|t| {
            t.get("name").and_then(|v| v.as_str()) == Some(name)
                || t.get("aliases")
                    .and_then(|v| v.as_array())
                    .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(name)))
        })
    }

    /// Every name a seat answers to, for "unknown seat" messages.
    fn seat_labels(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for t in self.tables("seat").iter() {
            out.extend(t.get("name").and_then(|v| v.as_str()).map(String::from));
            if let Some(a) = t.get("aliases").and_then(|v| v.as_array()) {
                out.extend(a.iter().filter_map(|x| x.as_str()).map(String::from));
            }
        }
        out
    }

    fn seat_table_checked(&mut self, name: &str) -> Result<&mut Table> {
        if self.seat_table(name).is_none() {
            let known = self.seat_labels();
            let known: Vec<&str> = known.iter().map(String::as_str).collect();
            return Err(crate::error::UserError::not_found(crate::suggest::unknown(
                "seat", name, &known,
            ))
            .into());
        }
        Ok(self.seat_table(name).expect("checked above"))
    }

    fn group_table_checked(&mut self, name: &str) -> Result<&mut Table> {
        if self.group_table(name).is_none() {
            let known: Vec<String> = self
                .tables("group")
                .iter()
                .filter_map(|t| t.get("name").and_then(|v| v.as_str()).map(String::from))
                .collect();
            let known: Vec<&str> = known.iter().map(String::as_str).collect();
            return Err(crate::error::UserError::not_found(crate::suggest::unknown(
                "group", name, &known,
            ))
            .into());
        }
        Ok(self.group_table(name).expect("checked above"))
    }

    pub fn add_seat(&mut self, name: &str, config_dir: &str, aliases: &[String]) -> Result<()> {
        if self.seat_table(name).is_some() {
            bail!("seat '{name}' already exists");
        }
        let known = self.seat_labels();
        for n in std::iter::once(name).chain(aliases.iter().map(String::as_str)) {
            // Configs that have one from before stay usable.
            if n.eq_ignore_ascii_case(crate::config::ALL) {
                bail!(
                    crate::error::UserError::new(format!(
                        "a seat can't be called '{n}': commands such as `seat guard` take it for every seat"
                    ))
                    .resolution("Give it another name")
                );
            }
            if let Some(k) = known.iter().find(|k| *k != n && k.eq_ignore_ascii_case(n)) {
                bail!(crate::error::UserError::new(format!(
                    "'{n}' differs from '{k}' in capitals only: on macOS and Windows the two would share their mail \
                     and other files kept by name"
                )));
            }
        }
        // What looks through one seat's folder would reach the other one's files.
        let at = |d: &str| {
            let home = crate::paths::home();
            crate::folders::key(&crate::folders::normalize(
                &crate::paths::from_home(d),
                &home,
            ))
        };
        let new = at(config_dir);
        for t in self.tables("seat").iter() {
            let text = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or_default();
            let there = at(text("config_dir"));
            if new != there && (new.starts_with(&there) || there.starts_with(&new)) {
                bail!(
                    crate::error::UserError::new(format!(
                        "{config_dir} and {}, the setup folder of seat '{}', are one inside the other",
                        text("config_dir"),
                        text("name")
                    ))
                    .resolution("Give the new seat a folder of its own: --config-dir")
                );
            }
        }
        let mut t = Table::new();
        t["name"] = value(name);
        if !aliases.is_empty() {
            t["aliases"] = value(aliases.iter().collect::<toml_edit::Array>());
        }
        t["config_dir"] = value(config_dir);
        self.tables("seat").push(t);
        Ok(())
    }

    /// Set a string field of a seat.
    pub fn set_seat(&mut self, seat: &str, key: &str, v: &str) -> Result<()> {
        let t = self.seat_table_checked(seat)?;
        t[key] = value(v);
        Ok(())
    }

    /// Set a field of a seat's `[seat.desktop]` table, creating the table after the seat's own keys.
    pub fn set_seat_desktop(&mut self, seat: &str, key: &str, v: &str) -> Result<()> {
        let t = self.seat_table_checked(seat)?;
        if !t.contains_key("desktop") {
            t.insert("desktop", Item::Table(Table::new()));
        }
        let d = match &mut t["desktop"] {
            Item::Table(d) => d,
            Item::Value(toml_edit::Value::InlineTable(d)) => {
                d.insert(key, v.into());
                return Ok(());
            }
            _ => bail!("seat '{seat}': `desktop` in the config is not a table"),
        };
        d[key] = value(v);
        Ok(())
    }

    /// Remove `key` from a seat's `[seat.desktop]`, and the table itself once it is empty. Whether it was there.
    pub fn unset_seat_desktop(&mut self, seat: &str, key: &str) -> Result<bool> {
        let t = self.seat_table_checked(seat)?;
        let (removed, empty) = match t.get_mut("desktop") {
            Some(Item::Table(d)) => (d.remove(key).is_some(), d.is_empty()),
            Some(Item::Value(toml_edit::Value::InlineTable(d))) => {
                (d.remove(key).is_some(), d.is_empty())
            }
            _ => (false, false),
        };
        if empty {
            t.remove("desktop");
        }
        Ok(removed)
    }

    /// Record the account (and plan) a seat must be signed into, in place of the one on record. A plan that isn't known
    /// stays as it is only while the account does.
    pub fn pin(
        &mut self,
        seat: &str,
        org_uuid: Option<&str>,
        org_name: Option<&str>,
        email: Option<&str>,
        plan: Option<&str>,
    ) -> Result<()> {
        let t = self.seat_table_checked(seat)?;
        let was = |k: &str| t.get(k).and_then(|v| v.as_str());
        let same = was("org_uuid") == org_uuid && was("email") == email;
        for (k, v) in [
            ("org_uuid", org_uuid),
            ("org_name", org_name),
            ("email", email),
            ("plan", plan),
        ] {
            match v {
                Some(v) => t[k] = value(v),
                None if k == "plan" && same => {}
                None => {
                    t.remove(k);
                }
            }
        }
        Ok(())
    }

    /// Add a `[[scope]]` (a vault value's seat, project and environment).
    pub fn add_scope(&mut self, s: &crate::vault::Scope) {
        let mut t = Table::new();
        t["ref"] = value(&s.reference);
        for (k, v) in [("seat", &s.seat), ("project", &s.project), ("env", &s.env)] {
            if let Some(v) = v {
                t[k] = value(v);
            }
        }
        self.tables("scope").push(t);
    }

    /// Take out the `[[scope]]`s `gone` names, and every vault value they held in the config (a secret's value in
    /// the keychain is the caller's). Returns their references.
    pub fn drop_scopes(&mut self, gone: impl Fn(&Table) -> bool) -> Vec<String> {
        let mut refs = Vec::new();
        let scopes = self.tables("scope");
        scopes.retain(|t| {
            if gone(t) {
                refs.extend(t.get("ref").and_then(|v| v.as_str()).map(str::to_string));
                false
            } else {
                true
            }
        });
        if scopes.is_empty() {
            self.doc.remove("scope");
        }
        if let Some(vault) = self
            .doc
            .get_mut("vault")
            .and_then(|i| i.as_table_like_mut())
        {
            for (_, entry) in vault.iter_mut() {
                if let Some(values) = entry
                    .as_table_like_mut()
                    .and_then(|e| e.get_mut("values"))
                    .and_then(|i| i.as_table_like_mut())
                {
                    for r in &refs {
                        values.remove(r);
                    }
                }
            }
        }
        refs
    }

    /// Add a `[[rule]]`.
    pub fn add_rule(&mut self, from: &str, to: &str, allow: &[&str]) {
        let mut t = Table::new();
        t["from"] = value(from);
        t["to"] = value(to);
        t["allow"] = value(toml_edit::Array::from_iter(allow.iter().copied()));
        self.tables("rule").push(t);
    }

    /// The table at `path` (e.g. `["sentinel"]`, `["preset", "review"]`), created if missing. Intermediate tables
    /// are implicit, so `[preset.review]` is written without an empty `[preset]`.
    pub fn table_at(&mut self, path: &[&str]) -> Result<&mut Table> {
        let mut t: &mut Table = self.doc.as_table_mut();
        for (i, key) in path.iter().enumerate() {
            if !t.contains_key(key) {
                let mut new = Table::new();
                new.set_implicit(i + 1 < path.len());
                t.insert(key, Item::Table(new));
            }
            t = t[*key].as_table_mut().with_context(|| {
                format!("'{}' in the config is not a table", path[..=i].join("."))
            })?;
        }
        Ok(t)
    }

    /// Set a value at `path` + `key`; `None` removes it (back to the default), and a top-level table it leaves empty
    /// goes too, so turning something off and on again leaves the file as it was.
    pub fn set(&mut self, path: &[&str], key: &str, v: Option<toml_edit::Value>) -> Result<()> {
        // A table written inline (`values = { b = "us" }`) is changed where it is.
        if let [parent @ .., last] = path
            && let Some(inline) = self
                .table_at(parent)?
                .get_mut(last)
                .and_then(|i| i.as_inline_table_mut())
        {
            match v {
                Some(v) => {
                    inline.insert(key, v);
                }
                None => {
                    inline.remove(key);
                }
            }
            return Ok(());
        }
        let t = if path.is_empty() {
            self.doc.as_table_mut()
        } else {
            self.table_at(path)?
        };
        match v {
            Some(v) => {
                t[key] = Item::Value(v);
            }
            None => {
                let emptied = t.remove(key).is_some() && t.is_empty();
                if emptied && let [table] = path {
                    self.doc.as_table_mut().remove(table);
                }
            }
        }
        Ok(())
    }

    /// Set any value of a seat; `None` removes it.
    pub fn set_seat_value(
        &mut self,
        seat: &str,
        key: &str,
        v: Option<toml_edit::Value>,
    ) -> Result<()> {
        let t = self.seat_table_checked(seat)?;
        match v {
            Some(v) => {
                t[key] = Item::Value(v);
            }
            None => {
                t.remove(key);
            }
        }
        Ok(())
    }

    /// `enabled = false` on a seat, or the key removed (enabled is the default).
    pub fn set_seat_enabled(&mut self, seat: &str, on: bool) -> Result<()> {
        let t = self.seat_table_checked(seat)?;
        if on {
            t.remove("enabled");
        } else {
            t["enabled"] = value(false);
        }
        Ok(())
    }

    /// Turn a preset on or off. A built-in one gets its own table (a copy of it), since a table replaces it.
    /// Write a preset's description, profiles and settings (`settings` as an inline-table value is spread into a
    /// `[preset.<name>.settings]` table). `enabled` and anything else in the table stay as they are.
    pub fn set_preset(
        &mut self,
        name: &str,
        description: &str,
        profiles: &[String],
        settings: &toml_edit::Value,
    ) -> Result<()> {
        let t = self.table_at(&["preset", name])?;
        if description.is_empty() {
            t.remove("description");
        } else {
            t["description"] = value(description);
        }
        if profiles.is_empty() {
            t.remove("profiles");
        } else {
            t["profiles"] = value(profiles.iter().collect::<toml_edit::Array>());
        }
        match settings.as_inline_table().filter(|o| !o.is_empty()) {
            Some(o) => {
                let mut st = Table::new();
                for (k, v) in o.iter() {
                    st[k] = Item::Value(v.clone());
                }
                t.insert("settings", Item::Table(st));
            }
            None => {
                t.remove("settings");
            }
        }
        Ok(())
    }

    pub fn set_preset_enabled(&mut self, cfg: &Config, name: &str, on: bool) -> Result<()> {
        let p = crate::preset::get(cfg, name)
            .ok_or_else(|| crate::error::UserError::not_found(crate::preset::unknown(cfg, name)))?;
        let t = self.table_at(&["preset", name])?;
        if p.builtin && !t.contains_key("profiles") {
            t["description"] = value(p.description.as_str());
            t["profiles"] = value(p.profiles.iter().collect::<toml_edit::Array>());
            if let Some(o) = p.extra.as_object().filter(|o| !o.is_empty()) {
                let mut st = Table::new();
                for (k, v) in o {
                    st[k.as_str()] = Item::Value(json_to_toml(v));
                }
                t.insert("settings", Item::Table(st));
            }
        }
        if on {
            t.remove("enabled");
        } else {
            t["enabled"] = value(false);
        }
        Ok(())
    }

    fn group_table(&mut self, name: &str) -> Option<&mut Table> {
        self.tables("group")
            .iter_mut()
            .find(|t| t.get("name").and_then(|v| v.as_str()) == Some(name))
    }

    pub fn set_group(&mut self, name: &str, key: &str, v: Option<toml_edit::Value>) -> Result<()> {
        let t = self.group_table_checked(name)?;
        match v {
            Some(v) => {
                t[key] = Item::Value(v);
            }
            None => {
                t.remove(key);
            }
        }
        Ok(())
    }

    /// A folder group's own `check`; one that sets nothing is removed.
    pub fn set_group_check(&mut self, name: &str, c: &crate::config::SeatCheck) -> Result<()> {
        let value = (*c != crate::config::SeatCheck::default()).then(|| {
            let mut t = toml_edit::InlineTable::new();
            if let Some(e) = c.enabled {
                t.insert("enabled", e.into());
            }
            if let Some(o) = c.output {
                t.insert("output", o.as_str().into());
            }
            if let Some(k) = &c.checks {
                t.insert(
                    "checks",
                    toml_edit::Value::Array(k.iter().map(|k| k.as_str()).collect()),
                );
            }
            toml_edit::Value::InlineTable(t)
        });
        self.set_group(name, "check", value)
    }

    pub fn add_group(&mut self, g: &crate::config::Group) -> Result<()> {
        if self.group_table(&g.name).is_some() {
            bail!("group '{}' already exists", g.name);
        }
        let mut t = Table::new();
        t["name"] = value(g.name.as_str());
        t["paths"] = value(g.paths.iter().collect::<toml_edit::Array>());
        t["preset"] = value(g.preset.as_str());
        if let Some(a) = g.apply {
            t["apply"] = value(a.as_str());
        }
        if let Some(s) = &g.sources {
            t["sources"] = value(s.iter().collect::<toml_edit::Array>());
        }
        self.tables("group").push(t);
        Ok(())
    }

    pub fn remove_group(&mut self, name: &str) -> bool {
        let groups = self.tables("group");
        let before = groups.len();
        groups.retain(|t| t.get("name").and_then(|v| v.as_str()) != Some(name));
        groups.len() != before
    }

    /// Take a seat out of the config, with everything that names it: its folder entries, its places in roles,
    /// rules and vault grants, its own vault values, the commands that start it, and `default_seat`. `names` is
    /// the seat's name and aliases. Nothing outside the config file is touched.
    pub fn remove_seat(&mut self, names: &[String]) -> Result<()> {
        let named = |v: Option<&toml_edit::Value>| {
            v.and_then(|v| v.as_str())
                .is_some_and(|s| names.iter().any(|n| n == s))
        };
        let main = names.first().context("no seat name")?.clone();
        self.seat_table_checked(&main)?;
        self.tables("seat")
            .retain(|t| t.get("name").and_then(|v| v.as_str()) != Some(main.as_str()));
        let mut their_folders = Vec::new();
        self.tables("folder").retain(|t| {
            let theirs = named(t.get("owner").and_then(|i| i.as_value()));
            if theirs {
                their_folders.extend(t.get("path").and_then(|v| v.as_str()).map(str::to_string));
            }
            !theirs
        });
        self.drop_scopes(|t| {
            named(t.get("seat").and_then(|i| i.as_value()))
                || t.get("project")
                    .and_then(|v| v.as_str())
                    .is_some_and(|p| their_folders.iter().any(|f| f == p))
        });
        self.tables("rule").retain(|t| {
            !named(t.get("from").and_then(|i| i.as_value()))
                && !named(t.get("to").and_then(|i| i.as_value()))
        });
        for key in ["seat", "folder", "rule"] {
            if self
                .doc
                .get(key)
                .and_then(|i| i.as_array_of_tables())
                .is_some_and(|a| a.is_empty())
            {
                self.doc.remove(key);
            }
        }
        if named(self.doc.get("default_seat").and_then(|i| i.as_value())) {
            self.doc.remove("default_seat");
        }
        let keep = |a: &mut toml_edit::Array| {
            a.retain(|x| !x.as_str().is_some_and(|s| names.iter().any(|n| n == s)))
        };
        if let Some(roles) = self.doc.get_mut("role").and_then(|i| i.as_table_like_mut()) {
            for (_, role) in roles.iter_mut() {
                if let Some(a) = role.get_mut("seats").and_then(|i| i.as_array_mut()) {
                    keep(a);
                }
            }
        }
        if let Some(vault) = self
            .doc
            .get_mut("vault")
            .and_then(|i| i.as_table_like_mut())
        {
            for (_, entry) in vault.iter_mut() {
                let Some(entry) = entry.as_table_like_mut() else {
                    continue;
                };
                if let Some(a) = entry.get_mut("grant").and_then(|i| i.as_array_mut()) {
                    keep(a);
                }
                if let Some(values) = entry.get_mut("values").and_then(|i| i.as_table_like_mut()) {
                    for n in names {
                        values.remove(n);
                    }
                }
            }
        }
        if let Some(commands) = self
            .doc
            .get_mut("command")
            .and_then(|i| i.as_table_like_mut())
        {
            let gone: Vec<String> = commands
                .iter()
                .filter(|(_, c)| named(c.get("seat").and_then(|i| i.as_value())))
                .map(|(k, _)| k.to_string())
                .collect();
            for k in gone {
                commands.remove(&k);
            }
            if commands.is_empty() {
                self.doc.remove("command");
            }
        }
        Ok(())
    }

    /// A `[command.<name>]` table, written whole (replacing one of that name).
    pub fn set_command(&mut self, name: &str, c: &crate::config::CommandDef) -> Result<()> {
        let text = toml::to_string(c)?;
        let table = text
            .parse::<DocumentMut>()
            .context("writing the command")?
            .as_table()
            .clone();
        let commands = self.table_at(&["command"])?;
        commands.set_implicit(true);
        commands.insert(name, Item::Table(table));
        Ok(())
    }

    /// Remove a `[command.<name>]`. Returns whether there was one.
    pub fn remove_command(&mut self, name: &str) -> bool {
        let Some(commands) = self
            .doc
            .get_mut("command")
            .and_then(|i| i.as_table_like_mut())
        else {
            return false;
        };
        let had = commands.remove(name).is_some();
        if commands.is_empty() {
            self.doc.remove("command");
        }
        had
    }

    /// The `[[folder]]` entries for `path`, however each spells it. A folder can be in the config more than once.
    fn folder_tables(&mut self, path: &Path) -> Vec<&mut Table> {
        let want = key_string(path);
        self.tables("folder")
            .iter_mut()
            .filter(|t| {
                t.get("path")
                    .and_then(|v| v.as_str())
                    .is_some_and(|p| key_string(&paths::expand(p)) == want)
            })
            .collect()
    }

    /// Give `path` to `owner` (a seat, "any" or "none"), in every entry there is for that folder.
    pub fn link(&mut self, path: &Path, owner: &str) {
        let shown = paths::contract(path);
        let there = self.folder_tables(path);
        if !there.is_empty() {
            for t in there {
                t["owner"] = value(owner);
            }
            return;
        }
        let mut t = Table::new();
        t["path"] = value(shown);
        t["owner"] = value(owner);
        self.tables("folder").push(t);
    }

    /// Set (or with None remove) a value of the `[[folder]]` for `path`.
    pub fn set_folder(
        &mut self,
        path: &Path,
        key: &str,
        v: Option<toml_edit::Value>,
    ) -> Result<()> {
        let there = self.folder_tables(path);
        if there.is_empty() {
            bail!("{} isn't a configured folder", paths::contract(path));
        }
        for t in there {
            match &v {
                Some(v) => t[key] = Item::Value(v.clone()),
                None => {
                    t.remove(key);
                }
            }
        }
        Ok(())
    }

    /// Remove a `[role.<name>]` section. Returns whether there was one.
    pub fn remove_role(&mut self, name: &str) -> bool {
        let Some(roles) = self.doc.get_mut("role").and_then(Item::as_table_like_mut) else {
            return false;
        };
        let had = roles.remove(name).is_some();
        if roles.is_empty() {
            self.doc.remove("role");
        }
        had
    }

    /// Make what `from` may do to `to` one rule allowing `allow`, in place of every rule between exactly these two;
    /// empty removes them. Rules through `*` or a seat's other roles stay.
    pub fn set_edge(&mut self, from: &str, to: &str, allow: &[&str]) {
        let rules = self.tables("rule");
        let mut i = 0;
        while i < rules.len() {
            let t = rules.get(i).expect("in range");
            let said = |k: &str| t.get(k).and_then(|v| v.as_str());
            if said("from") == Some(from) && said("to") == Some(to) {
                rules.remove(i);
            } else {
                i += 1;
            }
        }
        if !allow.is_empty() {
            self.add_rule(from, to, allow);
        }
    }

    /// Remove one `[[rule]]` that says exactly this. Returns whether there was one.
    pub fn remove_rule(&mut self, rule: &crate::team::Rule) -> bool {
        let rules = self.tables("rule");
        let found = rules.iter().position(|t| {
            let said = |k: &str| t.get(k).and_then(|v| v.as_str());
            let allow: Vec<&str> = t
                .get("allow")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            said("from") == Some(rule.from.as_str())
                && said("to") == Some(rule.to.as_str())
                && allow.len() == rule.allow.len()
                && rule.allow.iter().all(|x| allow.contains(&x.as_str()))
        });
        if let Some(i) = found {
            rules.remove(i);
        }
        found.is_some()
    }

    /// Remove the entry for exactly this folder. Returns whether there was one.
    pub fn unlink(&mut self, path: &Path) -> bool {
        let key = key_string(path);
        let folders = self.tables("folder");
        let before = folders.len();
        let mut gone = Vec::new();
        folders.retain(|t| {
            let p = t.get("path").and_then(|v| v.as_str());
            let it = p.is_some_and(|p| key_string(&paths::expand(p)) == key);
            if it {
                gone.extend(p.map(str::to_string));
            }
            !it
        });
        let removed = folders.len() != before;
        self.drop_project_scopes(&gone);
        removed
    }

    /// The scopes of projects that are no longer configured folders go, with their values.
    fn drop_project_scopes(&mut self, gone: &[String]) {
        if !gone.is_empty() {
            self.drop_scopes(|t| {
                t.get("project")
                    .and_then(|v| v.as_str())
                    .is_some_and(|p| gone.iter().any(|g| g == p))
            });
        }
    }

    /// Remove every folder entry whose folder doesn't exist; one that can't be looked at stays. Returns the removed paths, as written in the config.
    pub fn unlink_missing(&mut self) -> Vec<String> {
        let folders = self.tables("folder");
        let mut removed = Vec::new();
        folders.retain(|t| {
            let Some(p) = t.get("path").and_then(|v| v.as_str()) else {
                return true;
            };
            let missing = matches!(paths::from_home(p).try_exists(), Ok(false));
            if missing {
                removed.push(p.to_string());
            }
            !missing
        });
        self.drop_project_scopes(&removed);
        removed
    }
}

/// The folder entries `unlink --missing` would remove now, as the config spells them. Writes nothing.
pub fn missing_folders() -> Result<Vec<String>> {
    Ok(ConfigFile::open()?.unlink_missing())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_goes_into_an_inline_table_as_it_is_written() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("config.toml");
        std::fs::write(&path, "[[seat]]\nname = \"a\"\nconfig_dir = \"~/.ca\"\n[[seat]]\nname = \"b\"\nconfig_dir = \"~/.cb\"\n[vault.R]\nkind = \"placeholder\"\nvalues = { b = \"us\" }\n").unwrap();
        let mut f = ConfigFile::open_at(&path).unwrap();
        f.set(&["vault", "R", "values"], "a", Some("eu".into()))
            .unwrap();
        f.set(&["vault", "R", "values"], "b", None).unwrap();
        f.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("values = { a = \"eu\" }"), "{text}");
    }

    #[test]
    fn a_file_changed_since_it_was_read_is_not_overwritten() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("config.toml");
        std::fs::write(&path, "[[seat]]\nname = \"work\"\nconfig_dir = \"~/.cw\"\n").unwrap();
        let mut mine = ConfigFile::open_at(&path).unwrap();
        mine.add_seat("home", "~/.ch", &[]).unwrap();
        let mut theirs = ConfigFile::open_at(&path).unwrap();
        theirs.add_seat("lab", "~/.cl", &[]).unwrap();
        theirs.save().unwrap();
        let err = format!("{:#}", mine.save().unwrap_err());
        assert!(err.contains("changed since it was read"), "{err}");
        assert!(Config::load_from(&path).unwrap().seat("lab").is_some());
        // Its own writes don't count as someone else's.
        theirs.add_seat("extra", "~/.ce", &[]).unwrap();
        theirs.save().unwrap();
        // Nor may one that vanished be put back from memory.
        std::fs::remove_file(&path).unwrap();
        assert!(theirs.save().is_err());
        assert!(!path.exists());
    }

    #[test]
    fn edits_keep_comments_and_validate() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("config.toml");
        std::fs::write(
            &path,
            "# my notes\nenforcement = \"warn\"\n\n[[seat]]\nname = \"work\"\nconfig_dir = \"~/.cw\"\n",
        )
        .unwrap();
        let mut f = ConfigFile::open_at(&path).unwrap();
        f.add_seat("home", "~/.ch", &["h".into()]).unwrap();
        assert!(f.add_seat("h", "~/.x", &[]).is_err(), "alias taken");
        f.pin(
            "h",
            Some("org-1"),
            Some("Org"),
            Some("me@x.org"),
            Some("pro"),
        )
        .unwrap();
        let proj = paths::home().join("some-project");
        f.link(&proj, "home");
        f.link(&proj, "work"); // same folder: replaced, not added
        f.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# my notes"), "{text}");
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.folders.len(), 1);
        assert_eq!(cfg.folders[0].owner, "work");
        assert_eq!(cfg.folders[0].path, "~/some-project");
        assert_eq!(cfg.seat("home").unwrap().email.as_deref(), Some("me@x.org"));

        let mut f = ConfigFile::open_at(&path).unwrap();
        assert!(f.unlink(&proj));
        assert!(!f.unlink(&proj));
        f.link(&proj, "ghost");
        assert!(f.save().is_err(), "unknown seat is refused before writing");
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("some-project")
        );
    }
}
