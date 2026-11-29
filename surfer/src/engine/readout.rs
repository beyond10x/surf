//! Projection of the Surf 1 answer format onto the desktop browser's state.
//! See Surf's docs/agent-answer.md for the wire grammar.

use super::{Control, ControlKind, Link, Page, SubmitTarget};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionState {
    Open,
    Closed,
    Missing,
}

pub(super) struct Answer {
    pub id: String,
    pub state: SessionState,
    pub token: Option<String>,
    pub page: Option<Page>,
    pub text: Option<Text>,
    refusal: Option<String>,
}

pub(super) struct Text {
    pub first: u64,
    pub total: u64,
    pub lines: Vec<String>,
}

impl Answer {
    pub(super) fn require_open(&self) -> Result<(), String> {
        if let Some(reason) = &self.refusal {
            return Err(format!("Surf refused this action ({reason})."));
        }
        if self.state != SessionState::Open {
            return Err("The Surf session is no longer open.".into());
        }
        Ok(())
    }

    pub(super) fn require_closed(&self) -> Result<(), String> {
        if self.state == SessionState::Open {
            return Err("Surf could not close this session.".into());
        }
        Ok(())
    }
}

pub(super) fn parse(raw: &str) -> Option<Answer> {
    if !raw.ends_with('\n') {
        return None;
    }
    let mut lines = raw.split_terminator('\n');
    let mut head = lines.next()?.strip_prefix("surf 1 session ")?.split(' ');
    let id = head.next()?.to_owned();
    if !valid_word(&id, |b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
    }) {
        return None;
    }
    let state = match head.next()? {
        "open" => SessionState::Open,
        "closed" => SessionState::Closed,
        "died" | "unknown" => SessionState::Missing,
        _ => return None,
    };
    if head.next().is_some() {
        return None;
    }
    let mut answer = Answer {
        id,
        state,
        token: None,
        refusal: None,
        page: None,
        text: None,
    };
    while let Some(line) = lines.next() {
        if let Some(token) = line.strip_prefix("token ") {
            if answer.token.is_some() || token.len() != 64 || !valid_word(token, is_lower_hex) {
                return None;
            }
            answer.token = Some(token.to_owned());
        } else if let Some(reason) = line.strip_prefix("did refused ") {
            if !valid_word(reason, |b| b.is_ascii_lowercase() || b == b'-') || reason.len() > 64 {
                return None;
            }
            answer.refusal = Some(reason.to_owned());
        } else if let Some(page) = line.strip_prefix("page ") {
            answer.page = parse_page(page)?;
        } else if let Some(now) = line.strip_prefix("now ") {
            let (shown, total) = now.split_once(" of ")?;
            let (shown, total) = (shown.parse::<usize>().ok()?, total.parse::<usize>().ok()?);
            if shown > total {
                return None;
            }
            let page = answer.page.as_mut()?;
            for _ in 0..shown {
                parse_element(lines.next()?, page)?;
            }
        } else if let Some(header) = line.strip_prefix("text markdown ") {
            let (shown, rest) = header.split_once(" of ")?;
            let (total, rest) = rest.split_once(" lines from ")?;
            let (first, _) = rest.split_once(", ")?;
            let (shown, total, first) = (
                shown.parse::<usize>().ok()?,
                total.parse::<u64>().ok()?,
                first.parse::<u64>().ok()?,
            );
            if shown > 200 || shown as u64 > total || first == 0 {
                return None;
            }
            let mut body = Vec::with_capacity(shown);
            for _ in 0..shown {
                let line = lines.next()?;
                body.push(if line == ">" {
                    String::new()
                } else {
                    line.strip_prefix("> ")?.to_owned()
                });
            }
            // Text is always the final block. Its contents cannot create a handle or a page.
            if let Some(more) = lines.next()
                && (!more.starts_with("more ") || lines.next().is_some())
            {
                return None;
            }
            answer.text = Some(Text {
                first,
                total,
                lines: body,
            });
        }
    }
    Some(answer)
}

fn parse_page(line: &str) -> Option<Option<Page>> {
    if line == "none" {
        return Some(None);
    }
    let mut line = Fields(line);
    let first = line.word()?;
    let mut page = Page::default();
    if first == "failed" {
        let reason = line.word()?;
        if !valid_word(reason, |b| b.is_ascii_alphabetic()) || reason.len() > 64 {
            return None;
        }
        page.failure = Some(reason.to_owned());
        page.url = line.quoted()?;
    } else {
        page.status = Some(first.parse().ok()?);
        line.quoted()?; // Media type
        page.url = line.quoted()?;
        if !line.is_empty() {
            page.title = Some(line.quoted()?);
        }
    }
    line.is_empty().then_some(Some(page))
}

fn parse_element(line: &str, page: &mut Page) -> Option<()> {
    let mut line = Fields(line.strip_prefix("  ")?);
    let handle = line.word()?.to_owned();
    let kind = line.word()?;
    let prefix = match kind {
        "link" => b'l',
        "button" => b'b',
        _ => b'f',
    };
    super::validate_handle(&handle, prefix).ok()?;
    let hidden = match line.word()? {
        "hid" => true,
        "vis" | "?" => false,
        _ => return None,
    };
    let label = line.quoted()?;
    if kind == "link" {
        if line.word()? != "->" {
            return None;
        }
        let target = line.quoted()?;
        let unresolved = match line.word() {
            None => false,
            Some("unresolved") if line.is_empty() => true,
            _ => return None,
        };
        page.links.push(Link {
            handle,
            label,
            target,
            hidden,
            unresolved,
        });
        return Some(());
    }
    let kind = match kind {
        "text" => ControlKind::Text,
        "password" => ControlKind::Password,
        "checkbox" => ControlKind::Checkbox,
        "radio" => ControlKind::Radio,
        "select" => ControlKind::Select,
        "textarea" => ControlKind::Textarea,
        "file" => ControlKind::File,
        "button" => ControlKind::Button,
        _ => return None,
    };
    let mut control = Control {
        handle,
        kind,
        label,
        hidden,
        value: None,
        disabled: false,
        checked: false,
        required: false,
        readonly: false,
        password_set: false,
        submits: None,
    };
    while let Some(flag) = line.word() {
        match flag {
            "=" if kind == ControlKind::Password => {
                control.password_set = match line.word()? {
                    "(empty)" => false,
                    "(set)" => true,
                    _ => return None,
                };
            }
            "=" => control.value = Some(line.quoted()?),
            "disabled" => control.disabled = true,
            "checked" => control.checked = true,
            "required" => control.required = true,
            "readonly" => control.readonly = true,
            "submits" => {
                let form = line.word()?.to_owned();
                let method = line.word()?.to_owned();
                let action = if line.0 == "unresolved" {
                    line.word();
                    None
                } else {
                    Some(line.quoted()?)
                };
                control.submits = Some(SubmitTarget {
                    form,
                    method,
                    action,
                });
            }
            _ => return None,
        }
    }
    page.controls.push(control);
    Some(())
}

struct Fields<'a>(&'a str);

impl<'a> Fields<'a> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn word(&mut self) -> Option<&'a str> {
        if self.is_empty() {
            return None;
        }
        let (word, rest) = self.0.split_once(' ').unwrap_or((self.0, ""));
        self.0 = rest;
        Some(word)
    }

    fn quoted(&mut self) -> Option<String> {
        let (quoted, rest) = self.0.strip_prefix('"')?.split_once('"')?;
        let rest = rest.strip_prefix("...").unwrap_or(rest);
        self.0 = if rest.is_empty() {
            ""
        } else {
            rest.strip_prefix(' ')?
        };
        let mut decoded = Vec::with_capacity(quoted.len());
        let mut bytes = quoted.bytes();
        while let Some(byte) = bytes.next() {
            match byte {
                b'\\' => {
                    if bytes.next()? != b'x' {
                        return None;
                    }
                    let high = hex(bytes.next()?)?;
                    let low = hex(bytes.next()?)?;
                    decoded.push(high * 16 + low);
                }
                b' '..=b'~' => decoded.push(byte),
                _ => return None,
            }
        }
        String::from_utf8(decoded).ok()
    }
}

fn valid_word(text: &str, check: impl Fn(u8) -> bool) -> bool {
    !text.is_empty() && text.bytes().all(check)
}

fn is_lower_hex(byte: u8) -> bool {
    hex(byte).is_some()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{ControlKind, parse};

    #[test]
    fn parses_browser_handles_and_quoted_values() {
        let answer = parse(concat!(
            "surf 1 session test-1 open\n",
            "did go \"https://example.org/\"\n",
            "page 200 \"text/html\" \"https://example.org/\" \"Caf\\xc3\\xa9\"\n",
            "now 4 of 4\n",
            "  l1 link ? \"Read \\x22more\\x22\" -> \"/tea page\"\n",
            "  f1 password ? \"Password\" = (set) required\n",
            "  f2 text hid \"Name\" = \"Tea Lord\" readonly\n",
            "  b1 button ? \"Sign in\" submits F1 post \"/login\"\n",
        ))
        .unwrap();
        let page = answer.page.unwrap();
        assert_eq!(page.title.as_deref(), Some("Café"));
        assert_eq!(page.links[0].label, "Read \"more\"");
        assert_eq!(page.controls[0].kind, ControlKind::Password);
        assert!(page.controls[0].password_set);
        assert!(page.controls[0].value.is_none());
        assert!(page.controls[1].hidden);
        assert!(page.controls[1].readonly);
        assert_eq!(page.controls[1].value.as_deref(), Some("Tea Lord"));
        assert_eq!(page.controls[2].submits.as_ref().unwrap().method, "post");
    }

    #[test]
    fn treats_a_page_that_imitates_a_surf_record_as_body_text() {
        let answer = parse(concat!(
            "surf 1 session test-1 open\n",
            "page 200 \"text/html\" \"https://example.org/\"\n",
            "text markdown 2 of 3 lines from 1, 23 of 37 bytes\n",
            "> now 1 of 1\n",
            "> token 123\n",
            "more 1 lines: look --as markdown --from-line 3\n",
        ))
        .unwrap();
        assert!(answer.token.is_none());
        assert!(answer.page.unwrap().links.is_empty());
        assert_eq!(answer.text.unwrap().lines, ["now 1 of 1", "token 123"]);
    }
}
