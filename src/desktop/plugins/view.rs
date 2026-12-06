//! The declarative UI a package contributes: a small tree of headings, text, buttons and
//! progress bars that Juniper renders with its own components, so a package never injects markup
//! or event handlers. Text may hold `{path}` templates, read from the [`super::Scope`] the
//! package is allowed to see (`{track.title}`, `{playback.progress}`, `{settings.size}`...).

use crate::i18n::{t, tf};
use serde::{Deserialize, Serialize};

/// The most nodes and the deepest nesting a view may have.
const MAX_NODES: usize = 200;
const MAX_DEPTH: usize = 8;
const MAX_TEXT: usize = 500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tone {
    #[default]
    Normal,
    Muted,
    Accent,
}

impl Tone {
    pub fn key(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Muted => "muted",
            Self::Accent => "accent",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ViewNode {
    Column {
        children: Vec<ViewNode>,
    },
    Row {
        children: Vec<ViewNode>,
    },
    Heading {
        text: String,
    },
    Text {
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    /// `action` is either a key the package handles (`action` event) or one of
    /// [`PLAYER_ACTIONS`], which needs the `playback-control` permission.
    Button {
        label: String,
        action: String,
        #[serde(default)]
        primary: bool,
    },
    /// A bar filled to `value`, a template or number between 0 and 1.
    Progress {
        value: String,
        #[serde(default)]
        label: String,
    },
    Divider,
}

/// Button actions the app carries out itself.
pub const PLAYER_ACTIONS: [&str; 5] = ["player:toggle", "player:play", "player:pause", "player:next", "player:previous"];

impl ViewNode {
    /// Checks the size and the actions of a view, from a manifest or from the package's logic.
    pub fn check(&self) -> Result<(), String> {
        let mut count = 0;
        self.check_at(0, &mut count)
    }

    fn check_at(&self, depth: usize, count: &mut usize) -> Result<(), String> {
        *count += 1;
        if depth > MAX_DEPTH || *count > MAX_NODES {
            return Err(tf("вид больше {} элементов или глубже {} уровней", &[&MAX_NODES, &MAX_DEPTH]));
        }
        let text_ok = |text: &str| text.chars().count() <= MAX_TEXT;
        match self {
            Self::Column { children } | Self::Row { children } => {
                for child in children {
                    child.check_at(depth + 1, count)?;
                }
                Ok(())
            }
            Self::Heading { text } | Self::Text { text, .. } if !text_ok(text) => Err(tf("текст длиннее {} символов", &[&MAX_TEXT])),
            Self::Button { label, action, .. } => {
                if !text_ok(label) || label.trim().is_empty() {
                    return Err(t("у кнопки нет подписи").into());
                }
                if PLAYER_ACTIONS.contains(&action.as_str()) || super::manifest::valid_key(action) {
                    Ok(())
                } else {
                    Err(tf("действие «{}»: ключ из латиницы или {}", &[&action, &PLAYER_ACTIONS.join(", ")]))
                }
            }
            Self::Progress { value, label } if !text_ok(value) || !text_ok(label) => Err(t("слишком длинный progress").into()),
            _ => Ok(()),
        }
    }
}

/// Fills `{path}` templates from `scope`; `{{` and `}}` stand for braces. A path the package
/// may not read, or that does not exist, reads as nothing.
pub fn fill(template: &str, scope: &serde_json::Value) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut path = String::new();
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '}' {
                        closed = true;
                        break;
                    }
                    path.push(c);
                }
                if closed {
                    out.push_str(&lookup(scope, path.trim()));
                } else {
                    out.push('{');
                    out.push_str(&path);
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn lookup(scope: &serde_json::Value, path: &str) -> String {
    let mut value = scope;
    for part in path.split('.') {
        match value.get(part) {
            Some(next) => value = next,
            None => return String::new(),
        }
    }
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::Bool(true) => t("да").into(),
        serde_json::Value::Bool(false) => t("нет").into(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn templates_read_the_scope() {
        let scope = json!({"track": {"title": "Song", "duration": 185000}, "settings": {"on": true}});
        assert_eq!(fill("{track.title} · {track.duration}", &scope), "Song · 185000");
        assert_eq!(fill("{{literal}} {missing.path}{settings.on}", &scope), "{literal} да");
        assert_eq!(fill("{track}", &scope), "");
        assert_eq!(fill("unclosed {track.title", &scope), "unclosed {track.title");
    }

    #[test]
    fn views_are_checked() {
        let view: ViewNode = serde_json::from_value(json!({"type": "column", "children": [
            {"type": "heading", "text": "Hi"},
            {"type": "text", "text": "{track.title}", "tone": "muted"},
            {"type": "row", "children": [{"type": "button", "label": "Next", "action": "player:next"}]},
            {"type": "progress", "value": "{playback.progress}"},
            {"type": "divider"}
        ]}))
        .unwrap();
        assert!(view.check().is_ok());
        let bad = ViewNode::Button { label: "x".into(), action: "eval(js)".into(), primary: false };
        assert!(bad.check().is_err());
        let mut deep = ViewNode::Divider;
        for _ in 0..10 {
            deep = ViewNode::Column { children: vec![deep] };
        }
        assert!(deep.check().is_err());
        let wide = ViewNode::Column { children: vec![ViewNode::Divider; 300] };
        assert!(wide.check().is_err());
        assert!(serde_json::from_value::<ViewNode>(json!({"type": "html", "html": "<script>"})).is_err());
    }
}
