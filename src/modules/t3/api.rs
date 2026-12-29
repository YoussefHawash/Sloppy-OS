//! Direct client for T3 Code's environment HTTP API and orchestration v2 RPC.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::LazyLock;
use std::time::Duration;
use tungstenite::{Message, client_tls};
use url::{Host, Url};
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;
const TIMEOUT: Duration = Duration::from_secs(15);
const TAILSCALE_PROXY: &str = "127.0.0.1:1055";
static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| http_agent(None));
static TAILNET_HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    let proxy = ureq::Proxy::new(&format!("socks5h://{TAILSCALE_PROXY}"))
        .expect("valid local Tailscale proxy");
    http_agent(Some(proxy))
});

fn http_agent(proxy: Option<ureq::Proxy>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .proxy(proxy)
        .build()
        .into()
}

fn uses_tailnet(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain.trim_end_matches('.').ends_with(".ts.net"),
        Some(Host::Ipv4(ip)) => {
            let [a, b, ..] = ip.octets();
            a == 100 && (64..128).contains(&b)
        }
        Some(Host::Ipv6(ip)) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
        None => false,
    }
}

fn http(url: &Url) -> &'static ureq::Agent {
    if uses_tailnet(url) {
        &TAILNET_HTTP
    } else {
        &HTTP
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Env {
    pub name: String,
    pub url: String,
    token: String,
}

fn pairing_link(link: &str) -> Result<(Url, String)> {
    let mut url = Url::parse(link).map_err(|_| "Enter a valid T3 pairing URL.")?;
    if url.scheme() == "t3code" && url.host_str() == Some("pair") {
        let inner = url
            .query_pairs()
            .find(|(k, _)| k == "pairingUrl")
            .map(|(_, v)| v.into_owned())
            .ok_or("Invalid T3 app link.")?;
        url = Url::parse(&inner).map_err(|_| "Invalid T3 app link.")?;
    }
    if url.path() != "/pair" || !is_http_origin(&url) {
        return Err("Use the pairing URL from the T3 host.".into());
    }
    let token = url
        .fragment()
        .into_iter()
        .flat_map(|f| url::form_urlencoded::parse(f.as_bytes()))
        .chain(url.query_pairs())
        .find(|(key, value)| key == "token" && !value.is_empty())
        .map(|(_, value)| value.into_owned())
        .ok_or("The pairing URL is missing its code.")?;
    // Hosted pairing links embed the address of the real T3 server.
    let host = url
        .query_pairs()
        .find(|(key, _)| key == "host")
        .map(|(_, value)| value.into_owned());
    if let Some(host) = host {
        url = Url::parse(&host).map_err(|_| "Invalid T3 server address in the pairing URL.")?;
        if !is_http_origin(&url) {
            return Err("Invalid T3 server address in the pairing URL.".into());
        }
    }
    url.set_fragment(None);
    url.set_query(None);
    url.set_path("/");
    Ok((url, token))
}

fn is_http_origin(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
}

fn http_result(
    result: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Value> {
    let mut response = result.map_err(|err| match err {
        ureq::Error::StatusCode(401) => {
            "T3 rejected the credential. Pair again with a fresh link.".to_owned()
        }
        ureq::Error::StatusCode(403) => {
            "This T3 session lacks permission for that operation.".to_owned()
        }
        ureq::Error::StatusCode(code) => format!("T3 returned HTTP {code}."),
        _ => "Could not reach the T3 server.".to_owned(),
    })?;
    if !response.status().is_success() {
        return Err(format!("T3 returned HTTP {}.", response.status().as_u16()));
    }
    response
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_json()
        .map_err(|_| "Invalid or oversized T3 server response.".into())
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("T3 response is missing {key}."))
}

fn rows<'a>(value: &'a Value, key: &str) -> Result<&'a [Value]> {
    value[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("T3 response is missing {key}."))
}

impl Env {
    pub fn pair(name: String, link: &str) -> Result<Self> {
        let (url, credential) = pairing_link(link)?;
        let response = http_result(http(&url).post(format!("{url}oauth/token")).send_form([
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            (
                "subject_token_type",
                "urn:t3:params:oauth:token-type:environment-bootstrap",
            ),
            (
                "requested_token_type",
                "urn:ietf:params:oauth:token-type:access_token",
            ),
            ("subject_token", &credential),
            ("client_label", "Debian Tablet"),
            ("client_os", "linux"),
        ]))?;
        let env = Self {
            name,
            url: url.to_string(),
            token: field(&response, "access_token")?.into(),
        };
        env.shell()?;
        Ok(env)
    }

    fn endpoint(&self, path: &str) -> Result<Url> {
        if self.token.is_empty() {
            return Err("Add an environment with a T3 pairing link.".into());
        }
        Url::parse(&self.url)
            .and_then(|url| url.join(path))
            .map_err(|_| "Invalid saved T3 address. Pair the environment again.".into())
    }

    fn get(&self, path: &str) -> Result<Value> {
        let url = self.endpoint(path)?;
        http_result(
            http(&url)
                .get(url.as_str())
                .header("authorization", format!("Bearer {}", self.token))
                .header("x-t3-orchestration-protocol", "2")
                .call(),
        )
    }

    fn rpc(&self, method: &str, payload: Value) -> Result<Value> {
        let ticket_url = self.endpoint("/api/auth/websocket-ticket/rpc")?;
        let ticket = http_result(
            http(&ticket_url)
                .post(ticket_url.as_str())
                .header("authorization", format!("Bearer {}", self.token))
                .send_empty(),
        )?;
        let mut url = self.endpoint("/ws")?;
        let secure = url.scheme() == "https";
        let host = url
            .host_str()
            .ok_or("Missing T3 server address.")?
            .trim_start_matches('[')
            .trim_end_matches(']');
        let port = url
            .port_or_known_default()
            .ok_or("Missing T3 server port.")?;
        let stream = if uses_tailnet(&url) {
            socks::Socks5Stream::connect(TAILSCALE_PROXY, (host, port))
                .map(socks::Socks5Stream::into_inner)
                .map_err(|_| "Could not reach the T3 server through Tailscale.")?
        } else {
            (host, port)
                .to_socket_addrs()
                .map_err(|_| "Could not resolve the T3 server.")?
                .find_map(|addr| TcpStream::connect_timeout(&addr, TIMEOUT).ok())
                .ok_or("Could not connect to the T3 server.")?
        };
        stream
            .set_read_timeout(Some(TIMEOUT))
            .map_err(|err| err.to_string())?;
        stream
            .set_write_timeout(Some(TIMEOUT))
            .map_err(|err| err.to_string())?;

        // Url allows switching between the HTTP and WebSocket schemes.
        url.set_scheme(if secure { "wss" } else { "ws" })
            .map_err(|_| "Invalid T3 WebSocket URL.")?;
        url.query_pairs_mut()
            .append_pair("orchestrationProtocol", "2")
            .append_pair("wsTicket", field(&ticket, "ticket")?);
        let (mut socket, _) =
            client_tls(url.as_str(), stream).map_err(|_| "Could not open the T3 WebSocket.")?;
        socket
            .send(Message::Text(
                json!({
                    "_tag": "Request", "id": "1", "tag": method, "payload": payload, "headers": []
                })
                .to_string()
                .into(),
            ))
            .map_err(|_| "Could not send the T3 request.")?;

        loop {
            let frame = socket
                .read()
                .map_err(|_| "T3 did not confirm the request. Check the thread before retrying.")?;
            if frame.is_close() {
                return Err("T3 closed the connection before replying.".into());
            }
            let Message::Text(text) = frame else { continue };
            let response: Value =
                serde_json::from_str(&text).map_err(|_| "Invalid T3 RPC response.")?;
            if response["_tag"] == "Defect" {
                return Err("The T3 server could not process the request.".into());
            }
            if response["_tag"] != "Exit" || response["requestId"] != "1" {
                continue;
            }
            let exit = &response["exit"];
            if exit["_tag"] == "Success" {
                let _ = socket.close(None);
                return Ok(exit["value"].clone());
            }
            return Err(exit["cause"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(|cause| {
                    cause["error"]["message"]
                        .as_str()
                        .or_else(|| cause["error"]["detail"].as_str())
                })
                .unwrap_or("The T3 server rejected the request.")
                .to_owned());
        }
    }

    fn shell(&self) -> Result<Value> {
        self.get("/api/orchestration/shell?omitIdleSubagents=true")
    }

    pub fn projects(&self) -> Result<Value> {
        let shell = self.shell()?;
        let threads = rows(&shell, "threads")?;
        let mut projects = Vec::new();
        for project in rows(&shell, "projects")?
            .iter()
            .filter(|p| p["archivedAt"].is_null())
        {
            let matching: Vec<_> = threads
                .iter()
                .filter(|t| listed(t) && t["projectId"] == project["id"])
                .collect();
            let updated = matching
                .iter()
                .filter_map(|t| t["updatedAt"].as_str())
                .max()
                .unwrap_or("");
            projects.push(json!({
                "id": project["id"], "title": project["title"], "root": project["workspaceRoot"],
                "threads": matching.len(), "updatedAt": updated,
                "running": matching.iter().filter(|t| status(t) == "running").count(),
                "active": matching.iter().filter(|t| matches!(status(t), "running" | "waiting"))
                    .map(|t| json!({ "title": t["title"], "status": status(t) })).collect::<Vec<_>>(),
            }));
        }
        projects.sort_by(|a, b| b["updatedAt"].as_str().cmp(&a["updatedAt"].as_str()));
        Ok(json!({ "projects": projects }))
    }

    pub fn poll(&self, project: &str, thread: &str, limit: usize) -> Result<Value> {
        let shell = self.shell()?;
        let threads = rows(&shell, "threads")?;
        let mut list: Vec<_> = threads
            .iter()
            .filter(|t| listed(t) && t["projectId"] == project)
            .map(thread_summary)
            .collect();
        list.sort_by(|a, b| b["updatedAt"].as_str().cmp(&a["updatedAt"].as_str()));
        let mut result = json!({ "threads": list });
        if !thread.is_empty() {
            match self.show(thread, threads.iter().find(|t| t["id"] == thread), limit) {
                Ok(show) => result["show"] = show,
                Err(error) => result["showError"] = json!(error),
            }
        }
        Ok(result)
    }

    fn show(&self, thread: &str, shell: Option<&Value>, limit: usize) -> Result<Value> {
        let id: String = url::form_urlencoded::byte_serialize(thread.as_bytes()).collect();
        let value = self.get(&format!("/api/orchestration/threads/{id}/bounded"))?;
        let projection = &value["projection"];
        let messages = rows(projection, "messages")?;
        let mut messages: Vec<_> = messages
            .iter()
            .filter(|m| matches!(m["role"].as_str(), Some("assistant" | "user")))
            .collect();
        messages.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
        let mut summary = thread_summary(shell.unwrap_or(&projection["thread"]));
        if shell.is_none() {
            if let Some(run) = rows(projection, "runs")?.last() {
                summary["status"] = json!(status(run));
            }
        }
        Ok(json!({
            "thread": summary, "messages": &messages[messages.len().saturating_sub(limit)..],
            "activity": activity(projection),
            "input": super::input::pending(projection, shell.and_then(|t| t["pendingRuntimeRequest"]["id"].as_str())),
        }))
    }

    fn config(&self) -> Result<Value> {
        self.rpc("server.getConfig", json!({}))
    }

    pub fn models(&self) -> Result<Value> {
        let config = self.config()?;
        let providers: Vec<_> = rows(&config, "providers")?.iter().filter(|p| p["enabled"] == true)
            .map(|p| {
                let models: Vec<_> = p["models"].as_array().into_iter().flatten()
                    .map(|m| json!({ "id": m["slug"], "name": m["name"], "options": m["capabilities"]["optionDescriptors"] })).collect();
                json!({ "id": p["instanceId"], "driver": p["driver"], "name": p["displayName"].as_str().or_else(|| p["driver"].as_str()), "models": models })
            }).filter(|p| p["models"].as_array().is_some_and(|m| !m.is_empty())).collect();
        Ok(json!({ "providers": providers }))
    }

    pub fn start(&self, project: &str, text: &str, choice: Option<Value>) -> Result<String> {
        let shell = self.shell()?;
        let project_data = rows(&shell, "projects")?
            .iter()
            .find(|p| p["id"] == project)
            .ok_or("That project is no longer available.")?;
        let config = self.config()?;
        let settings = &config["settings"];
        let overrides = &settings["projectSettingsOverrides"][project];
        let default_model = overrides
            .get("defaultModelSelection")
            .or_else(|| {
                project_data
                    .get("defaultModelSelection")
                    .filter(|m| m.is_object())
            })
            .unwrap_or(&settings["defaultModelSelection"]);
        let selection = match choice {
            Some(selection) => selection,
            None => [default_model, &settings["fallbackModelSelection"]]
                .into_iter()
                .find(|s| s.is_object())
                .cloned()
                .or_else(|| {
                    config["providers"]
                        .as_array()?
                        .iter()
                        .filter(|p| p["enabled"] == true && p["installed"] == true)
                        .find_map(|p| {
                            let models = p["models"].as_array()?;
                            let model = models
                                .iter()
                                .find(|m| m["isDefault"] == true)
                                .or_else(|| models.first())?;
                            Some(json!({ "instanceId": p["instanceId"], "model": model["slug"] }))
                        })
                })
                .ok_or("Choose a model before starting this thread.")?,
        };
        let title: String = text
            .lines()
            .next()
            .unwrap_or(text)
            .chars()
            .take(80)
            .collect();
        let result = self.rpc("orchestration.launchThread", json!({
            "commandId": Uuid::new_v4().to_string(), "projectId": project, "title": title,
            "generateTitle": true, "creationSource": "mobile", "modelSelection": selection, "interactionMode": "default",
            "runtimeMode": overrides["defaultRuntimeMode"].as_str()
                .or_else(|| settings["defaultRuntimeMode"].as_str()).unwrap_or("approval-required"),
            "workspaceStrategy": { "type": "root" },
            "initialMessage": { "text": text, "attachments": [] },
        }))?;
        Ok(field(&result, "threadId")?.to_owned())
    }

    pub fn send(&self, thread: &str, text: &str) -> Result<()> {
        self.rpc(
            "orchestration.dispatchCommand",
            json!({
                "type": "message.dispatch", "commandId": Uuid::new_v4().to_string(),
                "createdBy": "user", "creationSource": "mobile",
                "threadId": thread, "messageId": Uuid::new_v4().to_string(),
                "text": text, "attachments": [], "dispatchMode": { "type": "queue_after_active" },
            }),
        )?;
        Ok(())
    }

    pub fn respond(&self, thread: &str, request: &str, response: super::input::Response) -> Result<()> {
        let mut command = json!({
            "type": "runtime-request.respond", "commandId": Uuid::new_v4().to_string(),
            "threadId": thread, "requestId": request,
        });
        match response {
            super::input::Response::Answers(answers) => command["answers"] = Value::Object(answers),
            super::input::Response::Approval(decision) => command["decision"] = json!(decision),
        }
        self.rpc("orchestration.dispatchCommand", command)?;
        Ok(())
    }

    pub fn configure(&self, thread: &str, selection: Value) -> Result<Value> {
        let shell = self.shell()?;
        let current = rows(&shell, "threads")?
            .iter()
            .find(|t| t["id"] == thread)
            .ok_or("That thread is no longer available.")?;
        let command = if current["providerInstanceId"] == selection["instanceId"] {
            "thread.model-selection.set"
        } else {
            "provider.switch"
        };
        self.rpc(
            "orchestration.dispatchCommand",
            json!({
                "type": command, "commandId": Uuid::new_v4().to_string(), "threadId": thread,
                "modelSelection": selection,
            }),
        )
    }

    pub fn add_project(&self, path: &str, title: &str) -> Result<Value> {
        let title = if title.is_empty() {
            path.trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(path)
        } else {
            title
        };
        let url = self.endpoint("/api/projects/mutate")?;
        http_result(
            http(&url)
                .post(url.as_str())
                .header("authorization", format!("Bearer {}", self.token))
                .send_json(json!({
                    "type": "project.create", "commandId": Uuid::new_v4().to_string(),
                    "projectId": Uuid::new_v4().to_string(), "workspaceRoot": path, "title": title,
                })),
        )
    }

    pub fn usage(&self) -> Result<Value> {
        Ok(self.config()?["providers"].take())
    }

    pub fn image(&self, resource: &Value) -> Result<image::RgbImage> {
        let result = self.rpc(
            "assets.createUrl",
            json!({
                "resource": resource,
            }),
        )?;
        let path = field(&result, "relativeUrl")?;
        if !path.starts_with("/api/assets/") {
            return Err("Invalid image URL.".into());
        }
        let url = self.endpoint(path)?;
        let bytes = http(&url)
            .get(url.as_str())
            .call()
            .map_err(|_| "Could not download image.")?
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| "Could not read image.")?;
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| "Unknown image format.")?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        let photo = reader.decode().map_err(|_| "Could not decode image.")?;
        Ok(photo.thumbnail(900, 600).to_rgb8())
    }
}

fn activity(projection: &Value) -> Vec<Value> {
    let list = projection["visibleTurnItems"]
        .as_array()
        .filter(|rows| !rows.is_empty());
    let items = list.or_else(|| projection["turnItems"].as_array());
    let mut activity = Vec::new();
    for row in items.into_iter().flatten().rev() {
        let item = row.get("item").unwrap_or(row);
        let text = |key: &str| item[key].as_str().unwrap_or("");
        let mut photos = Vec::new();
        let (title, body) = match text("type") {
            "reasoning" => ("Reasoning".into(), text("text").to_owned()),
            "command_execution" => (
                "Command".into(),
                [text("input"), text("output")]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            "file_change" => ("File change".into(), text("fileName").to_owned()),
            "proposed_plan" => ("Plan".into(), text("markdown").to_owned()),
            "dynamic_tool" => {
                let output = &item["output"];
                let blocks = output
                    .as_array()
                    .or_else(|| output["content"].as_array())
                    .map(Vec::as_slice)
                    .or_else(|| (output["type"] == "image").then(|| std::slice::from_ref(output)));
                let mut body = String::new();
                if let Some(blocks) = blocks {
                    let thread = row["sourceThreadId"]
                        .as_str()
                        .or_else(|| projection["thread"]["id"].as_str());
                    let id = row["sourceItemId"].as_str().or_else(|| item["id"].as_str());
                    for block in blocks {
                        if let Some(text) = block["text"].as_str() {
                            if !body.is_empty() {
                                body.push('\n');
                            }
                            body.push_str(text);
                        }
                        let mime = block["mimeType"]
                            .as_str()
                            .or_else(|| block["source"]["media_type"].as_str());
                        if block["type"] == "image"
                            && photos.len() < 8
                            && mime.is_some_and(|m| {
                                matches!(m, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
                            })
                            && let (Some(thread), Some(id)) = (thread, id)
                        {
                            photos.push(json!({ "_tag": "tool-output-image", "threadId": thread, "itemId": id, "index": photos.len() }));
                        }
                    }
                } else if !output.is_null() {
                    body = output
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| output.to_string());
                }
                let name = item["toolName"].as_str().unwrap_or("Tool");
                (name.to_owned(), body)
            }
            _ => continue,
        };
        let (command, output) = if text("type") == "command_execution" { (text("input"), text("output")) } else { ("", "") };
        activity.push(json!({
            "title": title, "body": body.chars().take(1800).collect::<String>(), "photos": photos,
            "command": command.chars().take(1800).collect::<String>(),
            "output": output.chars().take(1800).collect::<String>(),
            "reasoning": text("type") == "reasoning", "runId": item["runId"],
            "at": if text("startedAt").is_empty() { text("updatedAt") } else { text("startedAt") },
        }));
        if activity.len() == 50 {
            break;
        }
    }
    activity
}

fn listed(thread: &Value) -> bool {
    thread["archivedAt"].is_null()
        && thread["deletedAt"].is_null()
        && thread["lineage"]["relationshipToParent"] != "subagent"
        && thread["lineage"]["sideChat"] != true
}

fn status(thread: &Value) -> &str {
    if !thread["pendingRuntimeRequest"].is_null() {
        return "waiting";
    }
    match thread["activityRunStatus"]
        .as_str()
        .or_else(|| thread["status"].as_str())
        .unwrap_or("idle")
    {
        "queued" | "preparing" | "starting" => "running",
        "cancelled" => "interrupted",
        status => status,
    }
}

fn thread_summary(thread: &Value) -> Value {
    json!({
        "threadId": thread["id"], "projectId": thread["projectId"], "title": thread["title"],
        "status": status(thread), "modelSelection": thread["modelSelection"], "model": thread["modelSelection"]["model"],
        "providerInstanceId": thread["providerInstanceId"], "branch": thread["branch"],
        "updatedAt": thread["updatedAt"],
        "settled": thread["settledOverride"] == "settled" || !thread["settledAt"].is_null(),
        "pendingRequestCount": u8::from(!thread["pendingRuntimeRequest"].is_null()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_keeps_tool_images_as_asset_references() {
        let projection = json!({
            "thread": { "id": "thread" },
            "visibleTurnItems": [
                { "sourceThreadId": "source", "sourceItemId": "reason", "item": {
                    "type": "reasoning", "text": "Checking the inputs",
                }},
                { "sourceThreadId": "source", "sourceItemId": "image", "item": {
                    "type": "dynamic_tool", "toolName": "Screenshot", "output": {
                        "content": [{"type": "image", "mimeType": "image/png", "data": "base64"},
                                    {"type": "text", "text": "Screen captured"}]
                    },
                }},
            ],
        });
        let rows = activity(&projection);
        assert_eq!(rows[0]["body"], "Screen captured");
        assert_eq!(
            rows[0]["photos"][0],
            json!({
                "_tag": "tool-output-image", "threadId": "source", "itemId": "image", "index": 0,
            })
        );
        assert_eq!(rows[1]["body"], "Checking the inputs");
    }

    #[test]
    fn routes_only_tailnet_addresses_through_tailscale() {
        for address in [
            "https://pc.example.ts.net",
            "http://100.64.0.1:3773",
            "https://[fd7a:115c:a1e0::1]",
        ] {
            assert!(uses_tailnet(&Url::parse(address).unwrap()));
        }
        for address in [
            "http://192.168.1.2:3773",
            "http://100.128.0.1",
            "https://pc.example.ts.net.example.org",
        ] {
            assert!(!uses_tailnet(&Url::parse(address).unwrap()));
        }
    }

    #[test]
    fn pairing_extracts_the_server_and_credential() {
        let direct = "http://[::1]:3773/pair#token=abc%2B123";
        let app_link = format!(
            "t3code://pair?{}",
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("pairingUrl", direct)
                .finish()
        );
        for link in [direct, &app_link] {
            let (server, credential) = pairing_link(link).unwrap();
            assert_eq!(server.as_str(), "http://[::1]:3773/");
            assert_eq!(credential, "abc+123");
        }
        let hosted = "https://app.t3.codes/pair?host=https%3A%2F%2Fpc.example#token=abc";
        let (server, credential) = pairing_link(hosted).unwrap();
        assert_eq!(server.as_str(), "https://pc.example/");
        assert_eq!(credential, "abc");
        assert!(pairing_link("https://pc.example/pair").is_err());
        assert!(pairing_link("https://pc.example/pair?host=file:///tmp#token=abc").is_err());
    }
}
