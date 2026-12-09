use crate::{BaseDocument, Node as BlitzDomNode, local_name};
use accesskit::{Node as AccessKitNode, NodeId, Role, Toggled, Tree, TreeUpdate};
use markup5ever::LocalName;

impl BaseDocument {
    pub fn build_accessibility_tree(&self) -> TreeUpdate {
        let mut nodes = std::collections::HashMap::new();
        let mut window = AccessKitNode::new(Role::Window);

        self.visit(|node_id, node| {
            let parent = node
                .parent
                .and_then(|parent_id| nodes.get_mut(&parent_id))
                .map(|(_, parent)| parent)
                .unwrap_or(&mut window);
            let (id, builder) = self.build_accessibility_node(node, parent);

            nodes.insert(node_id, (id, builder));
        });

        let mut nodes: Vec<_> = nodes
            .into_iter()
            .map(|(_, (id, node))| (id, node))
            .collect();
        nodes.push((NodeId(u64::MAX), window));

        let tree = Tree::new(NodeId(u64::MAX));
        TreeUpdate {
            nodes,
            tree: Some(tree),
            focus: NodeId(self.focus_node_id.map(|id| id as u64).unwrap_or(u64::MAX)),
        }
    }

    fn build_accessibility_node(
        &self,
        node: &BlitzDomNode,
        parent: &mut AccessKitNode,
    ) -> (NodeId, AccessKitNode) {
        let id = NodeId(node.id as u64);

        let mut builder = AccessKitNode::default();
        if node.id == 0 {
            builder.set_role(Role::Window)
        } else if let Some(element_data) = node.element_data() {
            let name = element_data.name.local.to_string();

            // An explicit `role` wins over the tag, as in browsers.
            let role = element_data
                .attr(LocalName::from("role"))
                .and_then(aria_role)
                .unwrap_or_else(|| match &*name {
                    "a" => Role::Link,
                    "aside" => Role::Complementary,
                    "button" => Role::Button,
                    "dialog" => Role::Dialog,
                    "div" | "span" => Role::GenericContainer,
                    "footer" => Role::ContentInfo,
                    "header" => Role::Header,
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Role::Heading,
                    "img" | "svg" => Role::Image,
                    "label" => Role::Label,
                    "li" => Role::ListItem,
                    "main" => Role::Main,
                    "nav" => Role::Navigation,
                    "ol" | "ul" => Role::List,
                    "p" => Role::Paragraph,
                    "section" => Role::Section,
                    "select" => Role::ComboBox,
                    "textarea" => Role::MultilineTextInput,
                    "input" => {
                        let ty = element_data.attr(local_name!("type")).unwrap_or("text");
                        match ty {
                            "number" => Role::NumberInput,
                            "checkbox" => Role::CheckBox,
                            "range" => Role::Slider,
                            "search" => Role::SearchInput,
                            _ => Role::TextInput,
                        }
                    }
                    _ => Role::Unknown,
                });

            builder.set_role(role);
            describe_aria(element_data, &mut builder);
            builder.set_html_tag(name);
        } else if node.is_text_node() {
            builder.set_role(Role::TextRun);
            builder.set_value(node.text_content());
            parent.push_labelled_by(id)
        }

        parent.push_child(id);

        (id, builder)
    }
}

/// The AccessKit role for an ARIA `role` value; unknown values fall back to the tag.
fn aria_role(role: &str) -> Option<Role> {
    Some(match role.split_ascii_whitespace().next()? {
        "alert" => Role::Alert,
        "alertdialog" => Role::AlertDialog,
        "button" => Role::Button,
        "checkbox" => Role::CheckBox,
        "combobox" => Role::ComboBox,
        "dialog" => Role::Dialog,
        "grid" => Role::Grid,
        "group" => Role::Group,
        "img" => Role::Image,
        "link" => Role::Link,
        "list" => Role::List,
        "listbox" => Role::ListBox,
        "listitem" => Role::ListItem,
        "main" => Role::Main,
        "menu" => Role::Menu,
        "menuitem" => Role::MenuItem,
        "menuitemradio" => Role::MenuItemRadio,
        "navigation" => Role::Navigation,
        "option" => Role::ListBoxOption,
        "progressbar" => Role::ProgressIndicator,
        "radio" => Role::RadioButton,
        "radiogroup" => Role::RadioGroup,
        "region" => Role::Region,
        "search" => Role::Search,
        "searchbox" => Role::SearchInput,
        "slider" => Role::Slider,
        "status" => Role::Status,
        "switch" => Role::Switch,
        "tab" => Role::Tab,
        "tablist" => Role::TabList,
        "tabpanel" => Role::TabPanel,
        "textbox" => Role::TextInput,
        "toolbar" => Role::Toolbar,
        "tooltip" => Role::Tooltip,
        _ => return None,
    })
}

/// Copies the ARIA states and properties a screen reader announces onto `builder`.
fn describe_aria(element: &crate::node::ElementData, builder: &mut AccessKitNode) {
    let attr = |name: &str| element.attr(LocalName::from(name));
    // Icon-only buttons carry their name in `aria-label`, else in `title`.
    if let Some(label) = attr("aria-label").or_else(|| attr("title")).filter(|label| !label.is_empty()) {
        builder.set_label(label);
    }
    let number = |name: &str| attr(name).and_then(|value| value.trim().parse::<f64>().ok()).filter(|value| value.is_finite());
    if let Some(value) = number("aria-valuenow") {
        builder.set_numeric_value(value);
    }
    if let Some(value) = number("aria-valuemin") {
        builder.set_min_numeric_value(value);
    }
    if let Some(value) = number("aria-valuemax") {
        builder.set_max_numeric_value(value);
    }
    if let Some(text) = attr("aria-valuetext") {
        builder.set_value(text);
    }
    match attr("aria-checked").or_else(|| attr("aria-pressed")) {
        Some("true") => builder.set_toggled(Toggled::True),
        Some("mixed") => builder.set_toggled(Toggled::Mixed),
        Some("false") => builder.set_toggled(Toggled::False),
        _ => {}
    }
    match attr("aria-selected") {
        Some("true") => builder.set_selected(true),
        Some("false") => builder.set_selected(false),
        _ => {}
    }
    match attr("aria-expanded") {
        Some("true") => builder.set_expanded(true),
        Some("false") => builder.set_expanded(false),
        _ => {}
    }
    if element.attr(local_name!("disabled")).is_some() || attr("aria-disabled") == Some("true") {
        builder.set_disabled();
    }
    if attr("aria-hidden") == Some("true") {
        builder.set_hidden();
    }
    if attr("aria-modal") == Some("true") {
        builder.set_modal();
    }
}
