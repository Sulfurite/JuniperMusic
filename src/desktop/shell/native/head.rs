//! The document head: the title and stylesheets components add.

use super::*;

pub(super) struct HeadDocument {
    pub(super) proxy: EventLoopProxy<BlitzShellEvent>,
    pub(super) window: WindowId,
}

impl document::Document for HeadDocument {
    fn eval(&self, script: String) -> document::Eval {
        NoOpDocument.eval(script)
    }

    fn create_head_element(
        &self,
        name: &str,
        attributes: &[(&str, String)],
        contents: Option<String>,
    ) {
        self.send(name, attributes, contents);
    }

    fn set_title(&self, title: String) {
        self.send("title", &[], Some(title));
    }

    fn create_meta(&self, props: document::MetaProps) {
        self.send("meta", &props.attributes(), None);
    }

    fn create_style(&self, props: document::StyleProps) {
        self.send("style", &props.attributes(), props.style_contents().ok());
    }

    fn create_link(&self, props: document::LinkProps) {
        self.send("link", &props.attributes(), None);
    }

    fn create_head_component(&self) -> bool {
        true
    }
}

impl HeadDocument {
    pub(super) fn send(&self, name: &str, attributes: &[(&str, String)], contents: Option<String>) {
        let _ = self.proxy.send_event(BlitzShellEvent::embedder_event(
            DioxusNativeEvent::CreateHeadElement {
                window: self.window,
                name: name.into(),
                attributes: attributes
                    .iter()
                    .map(|(key, value)| ((*key).into(), value.clone()))
                    .collect(),
                contents,
            },
        ));
    }
}
