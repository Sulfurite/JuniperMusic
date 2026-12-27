//! Apple ID authorized devices listing and deauthorization (`deauthorizeMachine`).

use super::*;
use quick_xml::{Reader, events::Event as XmlEvent};

/// Fallback URL for managing Apple ID authorized devices in the browser.
pub const APPLE_MANAGE_DEVICES_URL: &str = "https://finance-app.itunes.apple.com/account/settings";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedDevice {
    pub id: String,
    pub name: String,
    pub device_type: String,
    pub authorized_at: Option<String>,
    pub is_current: bool,
}

/// Builds the entry representing the current computer running Juniper Music.
pub fn current_pc_device() -> AuthorizedDevice {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Windows PC".to_owned());
    let mut hasher = Sha256::new();
    hasher.update(host.as_bytes());
    let digest = hasher.finalize();
    let mut id = String::from("pc-");
    for b in &digest[..6] {
        use std::fmt::Write as _;
        let _ = write!(id, "{b:02x}");
    }
    AuthorizedDevice {
        id,
        name: host,
        device_type: if cfg!(windows) {
            "Windows PC".into()
        } else if cfg!(target_os = "macos") {
            "Mac".into()
        } else {
            "Desktop".into()
        },
        authorized_at: None,
        is_current: true,
    }
}

/// Builds an Apple XML plist body for `deauthorizeMachine`.
pub fn build_deauthorize_plist(guid: &str) -> String {
    let escaped = guid
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
           <key>guid</key>\n\
           <string>{escaped}</string>\n\
         </dict>\n\
         </plist>\n"
    )
}

/// Parses an authorized devices response in either JSON or Apple XML plist format.
pub fn parse_devices_payload(raw: &str) -> Result<Vec<AuthorizedDevice>, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return parse_devices_json(trimmed);
    }
    if trimmed.starts_with('<') {
        return parse_devices_plist(trimmed);
    }
    Err(ApiError::Invalid)
}

fn parse_devices_json(raw: &str) -> Result<Vec<AuthorizedDevice>, ApiError> {
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|_| ApiError::Invalid)?;
    let list = if let Some(arr) = value.as_array() {
        arr
    } else if let Some(arr) = value
        .get("devices")
        .or_else(|| value.get("data"))
        .or_else(|| value.get("authorizedDevices"))
        .and_then(serde_json::Value::as_array)
    {
        arr
    } else {
        return Ok(Vec::new());
    };
    let mut devices = Vec::new();
    for entry in list {
        let attrs = entry.get("attributes").unwrap_or(entry);
        let id = entry
            .get("id")
            .or_else(|| attrs.get("guid"))
            .or_else(|| attrs.get("deviceId"))
            .or_else(|| attrs.get("machineId"))
            .and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .unwrap_or_default();
        let name = attrs
            .get("name")
            .or_else(|| attrs.get("deviceName"))
            .or_else(|| attrs.get("machineName"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if id.is_empty() || name.is_empty() {
            continue;
        }
        let device_type = attrs
            .get("deviceType")
            .or_else(|| attrs.get("platform"))
            .or_else(|| attrs.get("model"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Apple Music")
            .trim()
            .to_owned();
        let authorized_at = attrs
            .get("authorizedAt")
            .or_else(|| attrs.get("dateAuthorized"))
            .or_else(|| attrs.get("lastUsed"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let is_current = attrs
            .get("isCurrent")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        devices.push(AuthorizedDevice {
            id,
            name,
            device_type,
            authorized_at,
            is_current,
        });
    }
    Ok(devices)
}

fn parse_devices_plist(raw: &str) -> Result<Vec<AuthorizedDevice>, ApiError> {
    let mut reader = Reader::from_str(raw);
    reader.config_mut().trim_text(true);
    let mut devices = Vec::new();
    let mut in_array = false;
    let mut in_item_dict = false;
    let mut dict_depth = 0usize;
    let mut current_key = String::new();
    let mut reading_key = false;
    let mut reading_val = false;
    let mut fields: HashMap<String, String> = HashMap::new();

    loop {
        match reader.read_event() {
            Ok(XmlEvent::Start(e)) => match e.name().as_ref() {
                b"array" => in_array = true,
                b"dict" => {
                    dict_depth += 1;
                    if in_array && !in_item_dict {
                        in_item_dict = true;
                        fields.clear();
                    }
                }
                b"key" => reading_key = true,
                b"string" | b"integer" | b"date" if in_item_dict => reading_val = true,
                _ => {}
            },
            Ok(XmlEvent::Text(text)) => {
                let s = text.decode().map_err(|_| ApiError::Invalid)?.into_owned();
                if reading_key {
                    current_key = s;
                } else if reading_val && in_item_dict && !current_key.is_empty() {
                    fields.insert(current_key.clone(), s);
                }
            }
            Ok(XmlEvent::End(e)) => match e.name().as_ref() {
                b"key" => reading_key = false,
                b"string" | b"integer" | b"date" => reading_val = false,
                b"array" => in_array = false,
                b"dict" => {
                    if in_item_dict && dict_depth <= 2 {
                        in_item_dict = false;
                        let id = fields
                            .get("guid")
                            .or_else(|| fields.get("id"))
                            .or_else(|| fields.get("machine-id"))
                            .cloned()
                            .unwrap_or_default();
                        let name = fields
                            .get("name")
                            .or_else(|| fields.get("machine-name"))
                            .or_else(|| fields.get("device-name"))
                            .cloned()
                            .unwrap_or_default();
                        if !id.is_empty() && !name.is_empty() {
                            let device_type = fields
                                .get("device-type")
                                .or_else(|| fields.get("platform"))
                                .cloned()
                                .unwrap_or_else(|| "Apple Music".into());
                            let authorized_at = fields
                                .get("authorized-date")
                                .or_else(|| fields.get("date"))
                                .cloned();
                            devices.push(AuthorizedDevice {
                                id,
                                name,
                                device_type,
                                authorized_at,
                                is_current: false,
                            });
                        }
                        fields.clear();
                    }
                    dict_depth = dict_depth.saturating_sub(1);
                }
                _ => {}
            },
            Ok(XmlEvent::Eof) => break,
            Err(_) => return Err(ApiError::Invalid),
            _ => {}
        }
    }
    Ok(devices)
}

impl Catalog {
    /// Fetches authorized devices for the connected Apple ID.
    /// Always includes the current PC entry so the user can deauthorize it to free a slot.
    pub async fn fetch_authorized_devices(&self) -> Result<Vec<AuthorizedDevice>, ApiError> {
        let mut devices = Vec::new();
        if let Ok(mut url) = endpoint(&["me", "account", "devices"]) {
            let _ = url.set_host(Some(MEDIA_CATALOG_HOST));
            if let Ok(resp) = self.request(Method::GET, url, &[]).await
                && let Ok(bytes) = limited_body(resp, 1024 * 1024).await
                && let Ok(text) = std::str::from_utf8(&bytes)
                && let Ok(parsed) = parse_devices_payload(text)
            {
                devices = parsed;
            }
        }
        let current = current_pc_device();
        if !devices.iter().any(|d| d.is_current || d.name.eq_ignore_ascii_case(&current.name)) {
            devices.insert(0, current);
        }
        Ok(devices)
    }

    /// Requests deauthorization of a remote or current device from Apple Music.
    pub async fn deauthorize_device(&self, device: &AuthorizedDevice) -> Result<(), ApiError> {
        if device.id.trim().is_empty() {
            return Err(ApiError::Invalid);
        }
        self.check_rate_limit().await?;
        let mut url = endpoint(&["me", "account", "devices", &device.id])?;
        url.set_host(Some(MEDIA_CATALOG_HOST))
            .map_err(|_| ApiError::Invalid)?;
        let plist = build_deauthorize_plist(&device.id);
        let response = self
            .authorized(Method::DELETE, url)
            .header(reqwest::header::CONTENT_TYPE, "application/x-apple-plist")
            .body(plist)
            .send()
            .await
            .map_err(network_error)?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            self.record_rate_limit(response.headers());
            return Err(ApiError::RateLimited);
        }
        if response.status().is_success() || response.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        if device.is_current {
            // Current machine deauthorization is completed locally by native-core's deauthorizeDevice.
            crate::journal::info(
                "devices",
                format!(
                    "remote deauthorize returned HTTP {}; proceeding with local session deauthorization",
                    response.status().as_u16()
                ),
            );
            return Ok(());
        }
        checked_response(response).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_apple_xml_plist_and_json_device_lists() {
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0">
          <dict>
            <key>devices</key>
            <array>
              <dict>
                <key>guid</key><string>ABC123DEF</string>
                <key>machine-name</key><string>Studio Desktop</string>
                <key>device-type</key><string>Windows PC</string>
                <key>authorized-date</key><string>2026-03-14</string>
              </dict>
              <dict>
                <key>guid</key><string>XYZ999</string>
                <key>machine-name</key><string>MacBook Pro</string>
                <key>platform</key><string>macOS</string>
              </dict>
            </array>
          </dict>
        </plist>"#;
        let parsed = parse_devices_payload(plist).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "ABC123DEF");
        assert_eq!(parsed[0].name, "Studio Desktop");
        assert_eq!(parsed[0].device_type, "Windows PC");
        assert_eq!(parsed[0].authorized_at.as_deref(), Some("2026-03-14"));
        assert_eq!(parsed[1].name, "MacBook Pro");
        assert_eq!(parsed[1].device_type, "macOS");

        let json_payload = r#"{
            "devices": [
                {
                    "id": "dev-1",
                    "attributes": {
                        "name": "Living Room PC",
                        "deviceType": "Windows",
                        "authorizedAt": "2026-01-20",
                        "isCurrent": true
                    }
                }
            ]
        }"#;
        let from_json = parse_devices_payload(json_payload).unwrap();
        assert_eq!(from_json.len(), 1);
        assert_eq!(from_json[0].id, "dev-1");
        assert_eq!(from_json[0].name, "Living Room PC");
        assert!(from_json[0].is_current);

        let xml = build_deauthorize_plist("GUID-1<2>");
        assert!(xml.contains("<key>guid</key>"));
        assert!(xml.contains("<string>GUID-1&lt;2&gt;</string>"));

        assert_eq!(parse_devices_payload("not xml or json"), Err(ApiError::Invalid));
    }
}
