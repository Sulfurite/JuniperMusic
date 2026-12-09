//! `docs/plugin-manifest.schema.json` against the manifest it describes: every bundled package
//! and example matches it, broken manifests do not, and its lists of permissions, services,
//! icons and fields are the ones `manifest.rs` accepts.
//!
//! The validator below covers the JSON Schema keywords the file uses, except `pattern` (no
//! regular expression engine in the build); `Manifest::parse` still checks those rules.

use super::{
    manifest::{Feature, Manifest, PAGE_ICONS, Permission},
    sandbox::PUBLIC_TOKENS,
    view::PLAYER_ACTIONS,
};
use serde_json::{Value, json};
use std::path::Path;

fn schema() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/plugin-manifest.schema.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// Every `plugin.json` in the repository: the bundled packages and the examples.
fn manifests() -> Vec<(String, Value)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    for folder in ["assets/plugins", "examples/plugins"] {
        for entry in std::fs::read_dir(root.join(folder)).unwrap() {
            let path = entry.unwrap().path().join("plugin.json");
            if path.is_file() {
                let text = std::fs::read_to_string(&path).unwrap();
                found.push((path.display().to_string(), serde_json::from_str(&text).unwrap()));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// A small JSON Schema (2020-12) validator for the keywords the manifest schema uses.
struct Validator<'a> {
    root: &'a Value,
}

impl Validator<'_> {
    fn errors(&self, schema: &Value, value: &Value, at: &str) -> Vec<String> {
        let mut errors = Vec::new();
        self.check(schema, value, at, &mut errors);
        errors
    }

    fn valid(&self, schema: &Value, value: &Value) -> bool {
        self.errors(schema, value, "").is_empty()
    }

    fn check(&self, schema: &Value, value: &Value, at: &str, errors: &mut Vec<String>) {
        let schema = match schema {
            Value::Bool(true) => return,
            Value::Bool(false) => return errors.push(format!("{at}: not allowed")),
            Value::Object(schema) => schema,
            other => panic!("schema at {at} is {other}"),
        };
        if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            let name = reference.strip_prefix("#/$defs/").expect("local references only");
            let target = &self.root["$defs"][name];
            assert!(!target.is_null(), "{reference} is missing");
            self.check(target, value, at, errors);
            return self.check_rest(schema, value, at, errors);
        }
        let mut fail = |message: String| errors.push(format!("{at}: {message}"));
        if let Some(kind) = schema.get("type").and_then(Value::as_str) {
            let ok = match kind {
                "object" => value.is_object(),
                "array" => value.is_array(),
                "string" => value.is_string(),
                "boolean" => value.is_boolean(),
                "number" => value.is_number(),
                "integer" => value.is_i64() || value.is_u64(),
                other => panic!("type {other}"),
            };
            if !ok {
                return fail(format!("expected {kind}, found {value}"));
            }
        }
        if let Some(options) = schema.get("enum").and_then(Value::as_array)
            && !options.contains(value)
        {
            fail(format!("{value} is not one of {options:?}"));
        }
        if let Some(expected) = schema.get("const")
            && expected != value
        {
            fail(format!("{value} is not {expected}"));
        }
        let limit = |key: &str| schema.get(key).and_then(Value::as_u64).map(|limit| limit as usize);
        if let Some(text) = value.as_str() {
            let length = text.chars().count();
            if limit("minLength").is_some_and(|min| length < min) || limit("maxLength").is_some_and(|max| length > max) {
                fail(format!("{length} characters is out of range"));
            }
        }
        if let Some(number) = value.as_f64() {
            let bound = |key: &str| schema.get(key).and_then(Value::as_f64);
            if bound("minimum").is_some_and(|min| number < min) || bound("maximum").is_some_and(|max| number > max) {
                fail(format!("{number} is out of range"));
            }
        }
        drop(fail);
        self.check_rest(schema, value, at, errors);
    }

    /// The keywords that apply beside a `$ref`: containers and combinations.
    fn check_rest(&self, schema: &serde_json::Map<String, Value>, value: &Value, at: &str, errors: &mut Vec<String>) {
        let limit = |key: &str| schema.get(key).and_then(Value::as_u64).map(|limit| limit as usize);
        if let Some(items) = value.as_array() {
            if limit("minItems").is_some_and(|min| items.len() < min) || limit("maxItems").is_some_and(|max| items.len() > max) {
                errors.push(format!("{at}: {} items is out of range", items.len()));
            }
            if schema.get("uniqueItems") == Some(&Value::Bool(true))
                && items.iter().enumerate().any(|(index, item)| items[..index].contains(item))
            {
                errors.push(format!("{at}: items repeat"));
            }
            if let Some(item) = schema.get("items") {
                for (index, value) in items.iter().enumerate() {
                    self.check(item, value, &format!("{at}/{index}"), errors);
                }
            }
            if let Some(contains) = schema.get("contains")
                && !items.iter().any(|item| self.valid(contains, item))
            {
                errors.push(format!("{at}: no item matches `contains`"));
            }
        }
        if let Some(object) = value.as_object() {
            if limit("maxProperties").is_some_and(|max| object.len() > max) {
                errors.push(format!("{at}: too many properties"));
            }
            for required in schema.get("required").and_then(Value::as_array).into_iter().flatten() {
                if !object.contains_key(required.as_str().unwrap()) {
                    errors.push(format!("{at}: {required} is required"));
                }
            }
            let properties = schema.get("properties").and_then(Value::as_object);
            for (key, value) in object {
                let path = format!("{at}/{key}");
                if let Some(names) = schema.get("propertyNames") {
                    self.check(names, &Value::String(key.clone()), &path, errors);
                }
                match properties.and_then(|properties| properties.get(key)) {
                    Some(property) => self.check(property, value, &path, errors),
                    None => {
                        if let Some(additional) = schema.get("additionalProperties") {
                            self.check(additional, value, &path, errors);
                        }
                    }
                }
            }
        }
        for part in schema.get("allOf").and_then(Value::as_array).into_iter().flatten() {
            self.check(part, value, at, errors);
        }
        if let Some(options) = schema.get("anyOf").and_then(Value::as_array)
            && !options.iter().any(|option| self.valid(option, value))
        {
            errors.push(format!("{at}: matches none of anyOf"));
        }
        if let Some(options) = schema.get("oneOf").and_then(Value::as_array) {
            let matching = options.iter().filter(|option| self.valid(option, value)).count();
            if matching != 1 {
                errors.push(format!("{at}: matches {matching} of oneOf"));
            }
        }
        if let Some(condition) = schema.get("if") {
            let branch = if self.valid(condition, value) { schema.get("then") } else { schema.get("else") };
            if let Some(branch) = branch {
                self.check(branch, value, at, errors);
            }
        }
    }
}

#[test]
fn every_bundled_package_and_example_matches_the_schema() {
    let schema = schema();
    let validator = Validator { root: &schema };
    let manifests = manifests();
    assert!(manifests.len() >= 20, "{}", manifests.len());
    assert!(manifests.iter().any(|(path, _)| path.contains("now-playing")));
    assert!(manifests.iter().any(|(path, _)| path.contains("rose-quartz")));
    for (path, manifest) in &manifests {
        let errors = validator.errors(&schema, manifest, "");
        assert!(errors.is_empty(), "{path}: {errors:#?}");
        // And Juniper itself agrees.
        Manifest::parse_bundled(&manifest.to_string()).unwrap_or_else(|error| panic!("{path}: {error}"));
    }
}

#[test]
fn the_schema_refuses_what_juniper_refuses() {
    let schema = schema();
    let validator = Validator { root: &schema };
    let base = json!({ "api": 1, "id": "dev.example.hello", "kind": "extension", "name": "Hello", "version": "1.0.0", "author": "Dev" });
    assert!(validator.valid(&schema, &base));
    Manifest::parse(&base.to_string()).unwrap();
    let broken = [
        ("an unknown field", json!({ "typo": true })),
        ("a newer API", json!({ "api": 2 })),
        ("a theme without its section", json!({ "kind": "theme" })),
        ("network without hosts", json!({ "permissions": ["network"] })),
        ("hosts without network", json!({ "network": ["api.example.com"] })),
        ("an unknown permission", json!({ "permissions": ["files"] })),
        ("too many tags", json!({ "tags": ["a", "b", "c", "d", "e", "f"] })),
        ("a long name", json!({ "name": "x".repeat(49) })),
        ("an unknown setting type", json!({ "settings": [{ "key": "a", "label": "A", "type": "colour" }] })),
        ("a choice without options", json!({ "settings": [{ "key": "a", "label": "A", "type": "choice", "default": "x" }] })),
        ("a field of another setting type", json!({ "settings": [{ "key": "a", "label": "A", "type": "toggle", "max-length": 3 }] })),
        ("an unknown icon", json!({ "contributes": { "page": { "title": "P", "icon": "rocket", "view": { "type": "divider" } } } })),
        ("an unknown view node", json!({ "contributes": { "page": { "title": "P", "view": { "type": "image" } } } })),
        ("a duplicate service", json!({ "contributes": { "features": ["queue-time", "queue-time"] } })),
    ];
    for (what, change) in broken {
        let mut manifest = base.clone();
        for (key, value) in change.as_object().unwrap() {
            manifest[key] = value.clone();
        }
        assert!(!validator.valid(&schema, &manifest), "the schema accepts {what}");
        assert!(Manifest::parse(&manifest.to_string()).is_err(), "Juniper accepts {what}");
    }
}

/// The fields a struct with `deny_unknown_fields` accepts, read from serde's error for an
/// unknown one.
fn accepted_fields(error: &str) -> Vec<String> {
    let list = error.split("expected one of ").nth(1).unwrap_or_else(|| panic!("{error}"));
    let list = list.split(" at line").next().unwrap();
    let mut fields = list.split(", ").map(|field| field.trim_matches('`').to_owned()).collect::<Vec<_>>();
    fields.sort();
    fields
}

fn schema_fields(schema: &Value) -> Vec<String> {
    let mut fields = schema["properties"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    fields.sort();
    fields
}

#[test]
fn the_schema_lists_what_the_manifest_accepts() {
    let schema = schema();
    let unknown = |json: &str| Manifest::parse(json).unwrap_err();
    let base = r#""api":1,"id":"dev.example.hello","kind":"extension","name":"Hello","version":"1.0.0","author":"Dev""#;
    assert_eq!(accepted_fields(&unknown(&format!("{{{base},\"zz\":1}}"))), schema_fields(&schema));
    let defs = &schema["$defs"];
    assert_eq!(accepted_fields(&unknown(&format!("{{{base},\"contributes\":{{\"zz\":1}}}}"))), schema_fields(&defs["contributes"]));
    assert_eq!(accepted_fields(&unknown(&format!("{{{base},\"translations\":{{\"en\":{{\"zz\":1}}}}}}"))), schema_fields(&defs["translation"]));
    let theme = r#""api":1,"id":"dev.example.theme","kind":"theme","name":"T","version":"1.0.0","author":"Dev""#;
    assert_eq!(accepted_fields(&unknown(&format!("{{{theme},\"theme\":{{\"zz\":1}}}}"))), schema_fields(&defs["theme"]));

    let strings = |value: &Value| {
        let mut list = value.as_array().unwrap().iter().map(|item| item.as_str().unwrap().to_owned()).collect::<Vec<_>>();
        list.sort();
        list
    };
    let sorted = |list: &[&str]| {
        let mut list = list.iter().map(|item| (*item).to_owned()).collect::<Vec<_>>();
        list.sort();
        list
    };
    let features = Feature::ALL.map(Feature::key);
    assert_eq!(strings(&defs["contributes"]["properties"]["features"]["items"]["enum"]), sorted(&features));
    assert_eq!(strings(&defs["contributes"]["properties"]["page"]["properties"]["icon"]["enum"]), sorted(&PAGE_ICONS));
    assert_eq!(strings(&defs["theme"]["properties"]["tokens"]["propertyNames"]["enum"]), sorted(&PUBLIC_TOKENS));
    let actions = defs["view"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["properties"]["type"]["const"] == "button")
        .map(|button| strings(&button["properties"]["action"]["anyOf"][0]["enum"]))
        .unwrap();
    assert_eq!(actions, sorted(&PLAYER_ACTIONS));
    let permissions = strings(&schema["properties"]["permissions"]["items"]["enum"]);
    for permission in &permissions {
        let parsed: Permission = serde_json::from_value(Value::String(permission.clone())).unwrap();
        assert_eq!(parsed.key(), permission);
    }
    let error = serde_json::from_value::<Permission>(json!("zz")).unwrap_err().to_string();
    assert_eq!(accepted_fields(&error), permissions, "the schema lists every permission");
}
