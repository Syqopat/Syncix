//! Uploading images, sounds, videos and 3D models to Roblox (Open Cloud Assets API).
//!
//! The same rules as `syncix upload`: only an Open Cloud API key, read from SYNCIX_API_KEY
//! and never from the project; nothing is uploaded without --confirm. The key reaches curl
//! on its standard input, so it never shows in the process list.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DEFAULT_BASE_URL: &str = "https://apis.roblox.com";
const POLL_EVERY: Duration = Duration::from_secs(2);
const POLL_FOR: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AssetKind {
    Image,
    Audio,
    Video,
    Model,
}

impl AssetKind {
    pub fn of_extension(extension: &str) -> Option<Self> {
        Some(match extension {
            "png" | "jpg" | "jpeg" | "bmp" | "tga" => Self::Image,
            "mp3" | "ogg" | "wav" | "flac" => Self::Audio,
            "mp4" | "webm" | "mov" => Self::Video,
            "fbx" | "glb" | "gltf" | "obj" => Self::Model,
            _ => return None,
        })
    }

    /// Open Cloud's asset type. An image goes up as a Decal: that is the type Open Cloud
    /// takes images as; Studio finds the image inside it when the asset is put in place.
    pub fn open_cloud_type(self) -> &'static str {
        match self {
            Self::Image => "Decal",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Model => "Model",
        }
    }
}

pub fn content_type(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "bmp" => "image/bmp",
        "tga" => "image/tga",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "fbx" => "model/fbx",
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        "obj" => "model/obj",
        _ => return None,
    })
}

/// Who owns what is uploaded: Open Cloud needs one, and it must match the key's owner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Creator {
    User(u64),
    Group(u64),
}

impl Creator {
    /// `--user`/`--group` first, then `[assets] user_id` / `group_id` in syncix.toml.
    pub fn find(user_flag: Option<&str>, group_flag: Option<&str>, root: &Path) -> Result<Option<Self>, String> {
        let number = |text: &str, what: &str| text.parse::<u64>().map_err(|_| format!("{} takes a numeric id, not {}.", what, text));
        if let Some(text) = user_flag {
            return Ok(Some(Self::User(number(text, "--user")?)));
        }
        if let Some(text) = group_flag {
            return Ok(Some(Self::Group(number(text, "--group")?)));
        }
        let Ok(text) = std::fs::read_to_string(root.join("syncix.toml")) else { return Ok(None) };
        let Ok(config) = text.parse::<toml::Value>() else { return Ok(None) };
        let section = config.get("assets");
        let id = |key: &str| section.and_then(|s| s.get(key)).and_then(|v| v.as_integer()).map(|v| v as u64);
        Ok(match (id("user_id"), id("group_id")) {
            (Some(user), _) => Some(Self::User(user)),
            (None, Some(group)) => Some(Self::Group(group)),
            _ => None,
        })
    }

    fn json(self) -> serde_json::Value {
        match self {
            Self::User(id) => serde_json::json!({ "userId": id.to_string() }),
            Self::Group(id) => serde_json::json!({ "groupId": id.to_string() }),
        }
    }

    pub fn describe(self) -> String {
        match self {
            Self::User(id) => format!("user {}", id),
            Self::Group(id) => format!("group {}", id),
        }
    }
}

pub fn request_json(kind: AssetKind, name: &str, creator: Creator) -> serde_json::Value {
    serde_json::json!({
        "assetType": kind.open_cloud_type(),
        "displayName": name,
        "description": "Uploaded with Syncix",
        "creationContext": { "creator": creator.json() },
    })
}

fn base_url() -> String {
    std::env::var("SYNCIX_OPEN_CLOUD_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.to_string())
}

/// Uploads one file and waits until Roblox has made it an asset. Returns the asset id.
pub fn upload(path: &Path, kind: AssetKind, name: &str, creator: Creator, key: &str) -> Result<u64, String> {
    upload_to(&base_url(), path, kind, name, creator, key, POLL_EVERY)
}

fn upload_to(base: &str, path: &Path, kind: AssetKind, name: &str, creator: Creator, key: &str, poll_every: Duration) -> Result<u64, String> {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let content_type = content_type(&extension).ok_or_else(|| format!("Roblox does not take .{} files.", extension))?;
    let work = std::env::temp_dir().join(format!("syncix-asset-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let outcome = (|| {
        let request = work.join("request.json");
        std::fs::write(&request, request_json(kind, name, creator).to_string()).map_err(|e| e.to_string())?;
        let file = std::path::absolute(path).map_err(|e| e.to_string())?;
        let form = [
            format!("request=<{};type=application/json", request.display()),
            format!("fileContent=@\"{}\";type={}", curl_quoted(&file.display().to_string()), content_type),
        ];
        let reply = curl(key, &["-X", "POST", &format!("{}/assets/v1/assets", base), "-F", &form[0], "-F", &form[1]])?;
        let mut operation = reply;
        let started = Instant::now();
        loop {
            if operation["done"].as_bool() == Some(true) {
                return asset_id(&operation);
            }
            let id = operation_id(&operation).ok_or_else(|| format!("Roblox gave no operation to wait for: {}", operation))?;
            if started.elapsed() > POLL_FOR {
                return Err(format!("Roblox was still processing the upload after {} s (operation {}).", POLL_FOR.as_secs(), id));
            }
            std::thread::sleep(poll_every);
            operation = curl(key, &[&format!("{}/assets/v1/operations/{}", base, id)])?;
        }
    })();
    let _ = std::fs::remove_dir_all(&work);
    outcome
}

/// Text inside the quotes of a curl form field, where a backslash escapes: a Windows path
/// is full of them.
fn curl_quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn operation_id(operation: &serde_json::Value) -> Option<String> {
    operation["operationId"]
        .as_str()
        .or_else(|| operation["path"].as_str().and_then(|p| p.rsplit('/').next()))
        .filter(|id| !id.is_empty())
        .map(String::from)
}

fn asset_id(operation: &serde_json::Value) -> Result<u64, String> {
    if let Some(error) = operation.get("error") {
        return Err(format!("Roblox refused the asset: {}", error["message"].as_str().unwrap_or(&error.to_string())));
    }
    let response = &operation["response"];
    let id = &response["assetId"];
    id.as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| id.as_u64())
        .ok_or_else(|| format!("Roblox finished without an asset id: {}", operation))
}

const STATUS_MARK: &str = "\nSYNCIX_HTTP_STATUS:";

fn curl(key: &str, args: &[&str]) -> Result<serde_json::Value, String> {
    let mut child = Command::new("curl")
        .args(["-sS", "-K", "-", "-w", &format!("{}%{{http_code}}", STATUS_MARK)])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start curl: {}", e))?;
    let config = format!("header = \"x-api-key: {}\"\n", key.replace('\\', "\\\\").replace('"', "\\\""));
    child.stdin.take().unwrap().write_all(config.as_bytes()).map_err(|e| e.to_string())?;
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!("curl failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (body, status) = text.rsplit_once(STATUS_MARK).unwrap_or((&text, "0"));
    let status: u16 = status.trim().parse().unwrap_or(0);
    let json: serde_json::Value = serde_json::from_str(body).unwrap_or_else(|_| serde_json::json!({ "message": body.trim() }));
    if !(200..300).contains(&status) {
        let message = json["message"].as_str().map(String::from).unwrap_or_else(|| json.to_string());
        let hint = match status {
            401 | 403 => " Check that the key has the asset:read and asset:write scopes and belongs to the creator.",
            _ => "",
        };
        return Err(format!("Roblox answered {}: {}.{}", status, message.trim_end_matches('.'), hint));
    }
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_map_to_the_asset_types_open_cloud_takes() {
        assert_eq!(AssetKind::of_extension("png"), Some(AssetKind::Image));
        assert_eq!(AssetKind::of_extension("glb").unwrap().open_cloud_type(), "Model");
        assert_eq!(AssetKind::of_extension("png").unwrap().open_cloud_type(), "Decal");
        assert_eq!(content_type("mp3"), Some("audio/mpeg"));
        assert_eq!(content_type("glb"), Some("model/gltf-binary"));
        assert_eq!(AssetKind::of_extension("lua"), None);
    }

    #[test]
    fn a_windows_path_survives_curls_quoting() {
        assert_eq!(curl_quoted(r"C:\a\b.png"), r"C:\\a\\b.png");
        assert_eq!(curl_quoted(r#"a"b"#), r#"a\"b"#);
    }

    #[test]
    fn the_request_names_the_creator() {
        let request = request_json(AssetKind::Audio, "Theme", Creator::Group(42));
        assert_eq!(request["assetType"], "Audio");
        assert_eq!(request["creationContext"]["creator"]["groupId"], "42");
    }

    #[test]
    fn the_creator_comes_from_a_flag_or_the_project() {
        let dir = std::env::temp_dir().join(format!("syncix-creator-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Creator::find(None, None, &dir).unwrap(), None);
        std::fs::write(dir.join("syncix.toml"), "[assets]\ngroup_id = 7\n").unwrap();
        assert_eq!(Creator::find(None, None, &dir).unwrap(), Some(Creator::Group(7)));
        assert_eq!(Creator::find(Some("9"), None, &dir).unwrap(), Some(Creator::User(9)));
        assert!(Creator::find(Some("me"), None, &dir).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A stand-in for Open Cloud that answers an upload, then one poll, and hands back
    /// every request it got.
    fn fake_open_cloud(answers: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{BufRead, BufReader, Read};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    head.push_str(&line);
                }
                let length = head
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                    .unwrap_or(0);
                let mut content = vec![0; length];
                reader.read_exact(&mut content).unwrap();
                requests.push(format!("{}{}", head, String::from_utf8_lossy(&content)));
                let reply = format!("HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, body.len(), body);
                stream.write_all(reply.as_bytes()).unwrap();
            }
            requests
        });
        (base, server)
    }

    fn sound_file() -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("syncix-upload-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Theme; final.mp3");
        std::fs::write(&file, b"ID3-fake-sound").unwrap();
        (dir, file)
    }

    #[test]
    fn an_upload_sends_the_file_and_waits_for_the_asset() {
        let (base, server) = fake_open_cloud(vec![
            (200, r#"{"path":"operations/op1","operationId":"op1","done":false}"#),
            (200, r#"{"path":"operations/op1","done":true,"response":{"assetId":"987"}}"#),
        ]);
        let (dir, file) = sound_file();
        let id = upload_to(&base, &file, AssetKind::Audio, "Theme", Creator::User(5), "test-key", Duration::from_millis(10)).unwrap();
        assert_eq!(id, 987);
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("POST /assets/v1/assets "));
        assert!(requests[0].to_ascii_lowercase().contains("x-api-key: test-key"));
        assert!(requests[0].contains(r#""assetType":"Audio""#) && requests[0].contains(r#""userId":"5""#));
        assert!(requests[0].contains("Content-Type: audio/mpeg") && requests[0].contains("ID3-fake-sound"));
        assert!(requests[1].starts_with("GET /assets/v1/operations/op1 "));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_refused_key_says_which_scopes_it_needs() {
        let (base, server) = fake_open_cloud(vec![(401, r#"{"code":"UNAUTHENTICATED","message":"Invalid API Key"}"#)]);
        let (dir, file) = sound_file();
        let error = upload_to(&base, &file, AssetKind::Audio, "Theme", Creator::User(5), "test-key", Duration::from_millis(10)).unwrap_err();
        assert!(error.contains("401") && error.contains("Invalid API Key") && error.contains("asset:write"), "{}", error);
        server.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_finished_operation_gives_the_asset_id() {
        let done = serde_json::json!({ "path": "operations/abc", "done": true, "response": { "assetId": "123" } });
        assert_eq!(asset_id(&done).unwrap(), 123);
        assert_eq!(operation_id(&serde_json::json!({ "path": "operations/abc" })).as_deref(), Some("abc"));
        let refused = serde_json::json!({ "done": true, "error": { "message": "moderated" } });
        assert!(asset_id(&refused).unwrap_err().contains("moderated"));
    }
}
