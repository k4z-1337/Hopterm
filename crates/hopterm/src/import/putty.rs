//! Explicit, read-only import from the current user's PuTTY session keys.
//! Read only the allowlisted metadata. Never enumerate registry values.
use super::{Column, MAX_PROFILES, MAX_ROWS, Preview, Profile, Seen, metadata};

fn session_name(encoded: &str) -> Option<String> {
    let mut chars = encoded.bytes();
    let mut bytes = Vec::new();
    while let Some(b) = chars.next() {
        bytes.push(if b == b'%' {
            let upper = char::from(chars.next()?).to_digit(16)?;
            let lower = char::from(chars.next()?).to_digit(16)?;
            (upper * 16 + lower) as u8
        } else {
            b
        });
    }
    let name = String::from_utf8(bytes).ok()?;
    (!name.trim().is_empty() && !name.eq_ignore_ascii_case("Default Settings")).then_some(name)
}

fn session(
    key: &str,
    fallback: &str,
    mut text: impl FnMut(&str) -> Option<String>,
    mut number: impl FnMut(&str) -> Option<u32>,
) -> Option<Profile> {
    let name = session_name(key)?;
    // Dropping a proxy route could connect to a different endpoint.
    if !text("Protocol")?.eq_ignore_ascii_case("ssh") || number("ProxyMethod")? != 0 {
        return None;
    }
    let port = number("PortNumber")?;
    let host = text("HostName")?;
    let mut user = text("UserName")?;
    let host = if let Some((login, address)) = host.rsplit_once('@') {
        if login.is_empty() || (!user.is_empty() && login != user) {
            return None;
        }
        user = login.to_owned();
        address.to_owned()
    } else {
        host
    };
    if user.is_empty() {
        user = fallback.to_owned();
    }
    metadata(
        vec![name, host, user, port.to_string(), "PuTTY".into()],
        &[
            Column::Name,
            Column::Host,
            Column::User,
            Column::Port,
            Column::Group,
        ],
    )
}

fn preview(
    sessions: impl Iterator<Item = Option<Profile>>,
    existing: &[Profile],
) -> Result<Preview, String> {
    let mut seen = Seen::existing(existing);
    let mut hosts = Vec::new();
    let mut skipped = 0;
    for (i, candidate) in sessions.enumerate() {
        if i >= MAX_ROWS {
            return Err("PuTTY has more than 10,000 sessions.".into());
        }
        if let Some(host) = candidate
            && seen.accept(&host.address)
        {
            if hosts.len() + existing.len() >= MAX_PROFILES {
                return Err(format!(
                    "This import would exceed {MAX_PROFILES} saved hosts."
                ));
            }
            hosts.push(host);
        } else {
            skipped += 1;
        }
    }
    if hosts.is_empty() && skipped == 0 {
        return Err("No saved PuTTY sessions were found.".into());
    }
    Ok(Preview { hosts, skipped })
}

#[cfg(windows)]
fn registry(fallback: &str, existing: &[Profile]) -> Result<Preview, String> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE},
    };

    let sessions = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(
            r"Software\SimonTatham\PuTTY\Sessions",
            KEY_ENUMERATE_SUB_KEYS,
        )
        .map_err(|_| "No readable PuTTY sessions were found for this Windows account.")?;
    let rows = sessions.enum_keys().map(|entry| {
        let key = entry.ok()?;
        let record = sessions
            .open_subkey_with_flags(&key, KEY_QUERY_VALUE)
            .ok()?;
        if record.query_info().ok()?.max_value_len > 8192 {
            return None;
        }
        session(
            &key,
            fallback,
            |name| record.get_value(name).ok(),
            |name| record.get_value(name).ok(),
        )
    });
    preview(rows, existing)
}

#[cfg(windows)]
impl super::Import {
    pub(super) fn putty_options(&mut self, ui: &mut egui::Ui, existing: &[Profile]) {
        use crate::style::{Icon, action_button};

        ui.horizontal(|ui| {
            let load = action_button(ui, "Preview PuTTY", Icon::Windows)
                .on_hover_text("Read direct SSH sessions from this Windows account. No keys, passwords or commands.")
                .clicked();
            let user = ui.add(
                egui::TextEdit::singleline(&mut self.fallback_user)
                    .hint_text("Login for blank PuTTY usernames")
                    .char_limit(128)
                    .desired_width(280.),
            );
            if user.changed() || load {
                self.preview = None;
                self.error = None;
            }
            if load {
                match registry(&self.fallback_user, existing) {
                    Ok(data) => self.preview = Some(data),
                    Err(reason) => self.error = Some(reason),
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Method;

    fn fake(
        raw: &str,
        host: &str,
        user: &str,
        fallback: &str,
        proto: &str,
        proxy: u32,
        port: u32,
    ) -> Option<Profile> {
        session(
            raw,
            fallback,
            |name| {
                Some(
                    match name {
                        "Protocol" => proto,
                        "HostName" => host,
                        "UserName" => user,
                        _ => panic!("unexpected string field"),
                    }
                    .into(),
                )
            },
            |name| {
                Some(match name {
                    "PortNumber" => port,
                    "ProxyMethod" => proxy,
                    _ => panic!("unexpected number field"),
                })
            },
        )
    }

    #[test]
    fn imports_only_allowlisted_direct_ssh_metadata() {
        let p = fake(
            "M%C3%BCnchen%20%25",
            "alice@QA.Example",
            "",
            "bob",
            "ssh",
            0,
            2200,
        )
        .unwrap();
        assert_eq!(p.address.name, "München %");
        assert_eq!(p.address.target(), "alice@qa.example:2200");
        assert_eq!(p.address.group, "PuTTY");
        assert!(p.address.method == Method::Password);
        assert!(p.address.via.is_none() && p.key.as_os_str().is_empty() && p.credential.is_none());
        let fallback = fake("New", "[::1]", "", "ops", "SSH", 0, 22).unwrap();
        assert_eq!(fallback.address.user, "ops");
    }

    #[test]
    fn skip_malformed_ambiguous_proxied_and_non_ssh_rows() {
        for key in [
            "Default%20Settings",
            "%FF",
            "%",
            "%0x",
            "dev%00",
            "a%0A",
            " ",
        ] {
            assert!(fake(key, "site", "u", "", "ssh", 0, 22).is_none());
        }
        for (host, user, proto, proxy, port) in [
            ("dev", "", "ssh", 0, 22),
            ("dev", "u", "telnet", 0, 23),
            ("dev", "u", "ssh", 1, 22),
            ("dev", "u", "ssh", 0, 65536),
            ("a@dev", "bob", "ssh", 0, 22),
            ("https://site", "a", "ssh", 0, 22),
        ] {
            assert!(fake("sa", host, user, "", proto, proxy, port).is_none());
        }
    }

    #[test]
    fn preview_is_bounded_deduplicated_and_skips_invalid_entries() {
        let existing = fake("Old", "first", "u", "", "ssh", 0, 22).unwrap();
        let new = fake("New", "second", "u", "", "ssh", 0, 22);
        let rows = [Some(existing.clone()), None, new.clone(), new];
        let result = preview(rows.into_iter(), &[existing]).unwrap();
        assert_eq!(result.skipped, 3);
        assert_eq!(result.hosts.len(), 1);
        assert!(preview(std::iter::repeat_n(None, MAX_ROWS + 1), &[]).is_err());
    }
}
