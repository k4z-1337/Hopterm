//! Preview a bounded, metadata-only SSH host list before touching the workspace.
use crate::{
    App,
    model::{Address, MAX_PROFILES, Method, Profile},
    style::{ActionButton, Icon, accent, action_button, confirm, rule},
};
use egui::{Key, ScrollArea, Ui};
use std::{collections::HashSet, fs, io::Read, path::Path};
use zeroize::Zeroizing;

#[cfg(any(windows, test))]
mod putty;

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ROWS: usize = 10_000;
const BAD_HEADER: &str = "Use host and user, plus optional name, port, group and session type. Remove duplicate and additional columns.";
const READ_FAILED: &str = "Choose a readable UTF-8 CSV file up to 4 MiB.";

#[derive(Default)]
pub struct Import {
    #[cfg(windows)]
    fallback_user: String,
    preview: Option<Preview>,
    error: Option<String>,
}

struct Preview {
    hosts: Vec<Profile>,
    skipped: usize,
}

#[derive(Default)]
struct Seen {
    names: HashSet<String>,
    endpoints: HashSet<String>,
}

impl Seen {
    fn existing(hosts: &[Profile]) -> Self {
        let mut seen = Self::default();
        for host in hosts {
            seen.names.insert(host.address.name.to_lowercase());
            seen.endpoints.insert(host.address.endpoint());
        }
        seen
    }

    fn accept(&mut self, address: &Address) -> bool {
        let name = address.name.to_lowercase();
        let endpoint = address.endpoint();
        // A skipped row must not reserve its other, non-conflicting field.
        if self.names.contains(&name) || self.endpoints.contains(&endpoint) {
            return false;
        }
        self.names.insert(name);
        self.endpoints.insert(endpoint);
        true
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Name,
    Host,
    User,
    Port,
    Group,
    Kind,
}

// One physical line per record. Quoted commas and doubled quotes are allowed,
// but no control characters or trailing content after a closing quote.
fn fields(line: &str) -> Option<Vec<String>> {
    if line.len() > 4096 || line.contains(char::is_control) {
        return None;
    }
    let mut chars = line.chars().peekable();
    let mut fields = Vec::new();
    loop {
        if fields.len() >= 6 {
            return None;
        }
        let mut value = String::new();
        if chars.next_if_eq(&'"').is_some() {
            loop {
                match chars.next()? {
                    '"' if chars.next_if_eq(&'"').is_none() => break,
                    ch => value.push(ch),
                }
            }
        } else {
            while let Some(ch) = chars.next_if(|ch| *ch != ',') {
                if ch == '"' {
                    return None;
                }
                value.push(ch);
            }
        }
        fields.push(value);
        match chars.next() {
            None => return Some(fields),
            Some(',') => {}
            _ => return None,
        }
    }
}

fn columns(header: &str) -> Option<Vec<Column>> {
    let mut columns = Vec::new();
    for field in fields(header)? {
        let column = match field.trim().to_ascii_lowercase().as_str() {
            "name" | "sessionname" | "session name" => Column::Name,
            "host" | "hostname" | "remote host" => Column::Host,
            "user" | "username" => Column::User,
            "port" | "port number" => Column::Port,
            "group" | "folder" | "folder name" => Column::Group,
            "session type" | "sessiontype" => Column::Kind,
            _ => return None,
        };
        if columns.contains(&column) {
            return None;
        }
        columns.push(column);
    }
    (columns.contains(&Column::Host) && columns.contains(&Column::User)).then_some(columns)
}

fn profile(line: &str, layout: &[Column]) -> Option<Profile> {
    metadata(fields(line)?, layout)
}

fn metadata(values: Vec<String>, layout: &[Column]) -> Option<Profile> {
    if values.len() != layout.len() || values.iter().any(|s| s.contains(char::is_control)) {
        return None;
    }
    let mut host = Profile::default();
    let address = &mut host.address;
    address.method = Method::Password;
    for (column, value) in layout.iter().zip(values) {
        let value = value.trim();
        match column {
            Column::Name => address.name = value.into(),
            Column::Host => {
                if value.contains(['[', ']']) {
                    value
                        .strip_prefix('[')?
                        .strip_suffix(']')?
                        .parse::<std::net::Ipv6Addr>()
                        .ok()?;
                }
                address.host = value.into();
            }
            Column::User => {
                if !value
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_-.@$\\+".contains(c))
                {
                    return None;
                }
                address.user = value.into();
            }
            Column::Port if !value.is_empty() => {
                if !value.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                address.port = value.parse().ok()?;
            }
            Column::Group => address.group = value.into(),
            Column::Kind if !value.eq_ignore_ascii_case("ssh") => return None,
            _ => {}
        }
    }
    address.normalize().ok()?;
    (address.name.len() <= 160).then_some(host)
}

impl Preview {
    fn read(path: &Path, existing: &[Profile]) -> Result<Self, String> {
        let meta = path.symlink_metadata().map_err(|_| READ_FAILED)?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return Err(READ_FAILED.into());
        }
        let mut data = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
        fs::File::open(path)
            .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut data))
            .map_err(|_| READ_FAILED)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(READ_FAILED.into());
        }
        Self::parse(
            std::str::from_utf8(&data).map_err(|_| READ_FAILED)?,
            existing,
        )
    }

    fn parse(csv: &str, existing: &[Profile]) -> Result<Self, String> {
        let mut lines = csv.strip_prefix('\u{feff}').unwrap_or(csv).lines();
        let layout = lines.next().and_then(columns).ok_or(BAD_HEADER)?;
        let mut seen = Seen::existing(existing);
        let mut hosts = Vec::new();
        let mut skipped = 0;
        for (i, line) in lines.enumerate() {
            if i >= MAX_ROWS {
                return Err("Choose a CSV with at most 10,000 data lines.".into());
            }
            if line.is_empty() {
                continue;
            }
            let host = profile(line, &layout).ok_or_else(|| {
                format!(
                    "Check line {}. Use one SSH host per line and match the header exactly.",
                    i + 2
                )
            })?;
            if seen.accept(&host.address) {
                hosts.push(host);
            } else {
                skipped += 1;
            }
        }
        if hosts.is_empty() && skipped == 0 {
            return Err("The CSV has no hosts.".into());
        }
        if hosts.len() + existing.len() > MAX_PROFILES {
            return Err(format!(
                "This import would exceed the limit of {MAX_PROFILES} saved hosts."
            ));
        }
        Ok(Self { hosts, skipped })
    }

    fn commit(&self, app: &mut App) -> crate::model::Result<()> {
        let before = app.work.hosts.len();
        let mut seen = Seen::existing(&app.work.hosts);
        if self.hosts.is_empty()
            || before + self.hosts.len() > MAX_PROFILES
            || !self.hosts.iter().all(|p| seen.accept(&p.address))
        {
            return Err("Saved hosts changed. Refresh the preview before importing.");
        }
        app.work.hosts.extend_from_slice(&self.hosts);
        if let Err(reason) = app.persist() {
            app.work.hosts.truncate(before);
            return Err(reason);
        }
        Ok(())
    }
}

impl Import {
    pub fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        ui.heading("Import SSH hosts");
        ui.label("Choose a UTF-8 CSV with a header. Only host and user are required. A blank port uses 22.");
        ui.monospace("name,host,user,port,group");
        ui.weak(
            "Exclude passwords, keys, commands and fingerprints. New hosts prompt for a password.",
        );
        if action_button(ui, "Choose CSV…", Icon::Folder).clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("CSV", &["csv"])
                .pick_file()
        {
            *self = Self::default();
            match Preview::read(&path, &app.work.hosts) {
                Ok(data) => self.preview = Some(data),
                Err(reason) => self.error = Some(reason),
            }
        }
        #[cfg(windows)]
        self.putty_options(ui, &app.work.hosts);
        if let Some(preview) = &self.preview {
            rule(ui);
            let count = preview.hosts.len();
            ui.colored_label(
                accent(ui),
                format!("{count} new   ·   {} skipped", preview.skipped),
            );
            ui.weak("Duplicate names or endpoints and unsupported PuTTY sessions are skipped. Existing hosts stay unchanged.");
            let height = ui.text_style_height(&egui::TextStyle::Body);
            ScrollArea::vertical()
                .max_height(178.)
                .show_rows(ui, height, count, |ui, range| {
                    for p in &preview.hosts[range] {
                        let a = &p.address;
                        let group = if a.group.is_empty() {
                            String::new()
                        } else {
                            format!("   ·   {}", a.group)
                        };
                        let row = format!("{}   ·   {}{}", a.name, a.target(), group);
                        ui.add(egui::Label::new(&row).truncate()).on_hover_text(row);
                    }
                });
        }
        if let Some(reason) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, reason);
        }
        ui.horizontal(|ui| {
            if ui.add(ActionButton::new("Cancel")).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape))
            {
                return true;
            }
            if let Some(preview) = &self.preview
                && !preview.hosts.is_empty()
                && confirm(ui, "Import hosts", Icon::Plus).clicked()
            {
                match preview.commit(app) {
                    Ok(()) => {
                        app.tell(format!("SSH hosts imported · {}", preview.hosts.len()));
                        return true;
                    }
                    Err(reason) => self.error = Some(reason.into()),
                }
            }
            false
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_accept_utf8_quoted_names_and_ssh_only_vendor_headers() {
        let input = "\u{feff}SessionName,Hostname,Username,Port,Folder\r\n\
                     \"München, \"\"QA\"\"\",[2001:0db8::1],user,2200,\"工程, LAB\"\r\n";
        let preview = Preview::parse(input, &[]).unwrap();
        let p = &preview.hosts[0];
        assert_eq!(p.address.name, "München, \"QA\"");
        assert_eq!(p.address.group, "工程, LAB");
        assert_eq!(p.address.host, "2001:db8::1");
        assert_eq!(p.address.port, 2200);
        assert!(p.credential.is_none() && p.key.as_os_str().is_empty());
        assert!(p.address.method == Method::Password);

        let csv = "Session type,Remote Host,Username,Port\nSSH,Server.Example,ops,";
        let p = Preview::parse(csv, &[]).unwrap();
        assert_eq!(p.hosts[0].address.name, "server.example");
        assert_eq!(p.hosts[0].address.port, 22);
        assert!(Preview::parse(&csv.replace("SSH,", "RDP,"), &[]).is_err());
    }

    #[test]
    fn duplicates_skip_only_the_conflicting_row() {
        let saved = Preview::parse("name,host,user\nBlue,one,alice", &[]).unwrap();
        let csv = "user,host,name,port\n\
                   bob,ONE,red,22\n\
                   bob,two,BLUE,22\n\
                   bob,two,Red,22\n\
                   carol,two,green,22\n\
                   carol,three,RED,9022\n\
                   carol,two,green,9022";
        let incoming = Preview::parse(csv, &saved.hosts).unwrap();
        assert_eq!(incoming.skipped, 4);
        assert_eq!(incoming.hosts.len(), 2);
        assert_eq!(incoming.hosts[0].address.name, "Red");
        assert_eq!(incoming.hosts[1].address.name, "green");
    }

    #[test]
    fn malformed_or_sensitive_data_rejects_the_entire_file_without_echoing_it() {
        for column in [
            "password",
            "key file",
            "fingerprint",
            "command",
            "proxy",
            "hostname",
            "unknown",
        ] {
            let csv = format!("host,user,{column}\nexample,ops,PRIVATE");
            assert_eq!(Preview::parse(&csv, &[]).err().as_deref(), Some(BAD_HEADER));
        }
        for line in [
            "one,ops,22,PRIVATE",
            "one,ops:PRIVATE,22",
            "one,,22",
            "one,ops,65536",
            "one,ops,0",
            "one,ops,+1",
            "one,ops",
            "[example],ops,22",
            "ssh://PRIVATE@host,ops,22",
            "example,\u{202e}PRIVATE,22",
            "example,\"PRIVATE\"tail,22",
            "example,\"PRIVATE\nops\",22",
            "example,ops,2\0",
        ] {
            let csv = format!("host,user,port\nok,ops,22\n{line}");
            let message = Preview::parse(&csv, &[]).err().unwrap();
            assert!(message.contains("line 3") && !message.contains("PRIVATE"));
        }
        for file in [
            "",
            "host,user",
            "key",
            "host\nexample",
            "alice,example,ops,22,dev",
        ] {
            assert!(Preview::parse(file, &[]).is_err());
        }
    }

    #[test]
    fn file_and_profile_limits_apply_before_import() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test.csv");
        assert!(Preview::read(temp.path(), &[]).is_err());
        fs::write(&path, b"host,user\n\xff,alice").unwrap();
        assert!(Preview::read(&path, &[]).is_err());
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(Preview::read(&path, &[]).is_err());
        let mut data = "host,user\n".to_string();
        for i in 0..=MAX_PROFILES {
            data.push_str(&format!("host{i},user\n"));
        }
        assert!(Preview::parse(&data, &[]).is_err());
    }

    #[test]
    fn modal_requires_an_explicit_click_before_importing_previewed_hosts() {
        use egui::{Event, Modifiers, PointerButton, RawInput, Rect, vec2};
        let temp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = App::open(&ctx, Some(temp.path().to_owned()));
        app.add(crate::session::Tab::empty(1, "Local".into()));
        let csv = "host,user\none,alice\none,bob\ntwo,bob";
        app.dialog = Some(crate::Dialog::Import(Box::new(Import {
            #[cfg(windows)]
            fallback_user: String::new(),
            preview: Some(Preview::parse(csv, &[]).unwrap()),
            error: None,
        })));
        let draw = |app: &mut App, events| {
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(860., 560.))),
                events,
                ..Default::default()
            };
            ctx.run(raw, |ctx| app.dialogs(ctx))
        };
        for _ in 0..4 {
            draw(&mut app, vec![]);
        }
        let visible = draw(&mut app, vec![])
            .shapes
            .into_iter()
            .filter_map(|s| {
                let egui::Shape::Text(t) = s.shape else {
                    return None;
                };
                let rect = Rect::from_min_size(t.pos, t.galley.size());
                s.clip_rect
                    .expand(1.)
                    .contains_rect(rect)
                    .then(|| (t.galley.text().to_owned(), rect))
            })
            .collect::<std::collections::HashMap<_, _>>();
        assert!(visible.contains_key("2 new   ·   1 skipped"));
        assert!(visible.keys().any(|s| s.contains("alice@one:22")));
        let pos = visible["Import hosts"].center();
        draw(&mut app, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            assert!(app.work.hosts.is_empty());
            draw(
                &mut app,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        assert!(app.dialog.is_none());
        assert_eq!(app.work.hosts.len(), 2);
        assert_eq!(app.tabs.len(), 1);
    }

    #[test]
    fn preview_is_inert_and_commit_is_atomic_retriable_and_durable() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test.csv");
        let workspace = temp.path().join("workspace.json");
        fs::write(&path, "host,user\none,alice\ntwo,bob").unwrap();
        let ctx = egui::Context::default();
        let mut app = App::open(&ctx, Some(temp.path().to_owned()));
        let preview = Preview::read(&path, &app.work.hosts).unwrap();
        fs::write(&path, "host,user\nchanged,user").unwrap();
        assert!(app.work.hosts.is_empty() && !workspace.exists());
        // Prevent replacement without using platform-specific permission bits.
        fs::create_dir(&workspace).unwrap();
        assert!(preview.commit(&mut app).is_err());
        assert!(app.work.hosts.is_empty());
        fs::remove_dir(&workspace).unwrap();
        preview.commit(&mut app).unwrap();
        assert!(preview.commit(&mut app).is_err());
        assert_eq!(app.work.hosts.len(), 2);
        assert!(app.tabs.is_empty() && app.work.trust.is_empty());
        assert_eq!(app.store.as_ref().unwrap().generation(), 1);
        drop(app);
        let app = App::open(&ctx, Some(temp.path().to_owned()));
        assert_eq!(app.work.hosts[0].address.host, "one");
        assert_eq!(app.work.hosts[1].address.host, "two");
    }
}
