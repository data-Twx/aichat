use super::*;

use crate::config::{Config, GlobalConfig};
use crate::utils::{hex_encode, strip_think_tag};

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const API_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const AUTH_URL: &str = "https://auth.openai.com/oauth/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const DEFAULT_AUTH_FILE: &str = "chatgpt-auth.json";

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ChatGPTConfig {
    pub name: Option<String>,
    pub auth_file: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelData>,
    pub patch: Option<RequestPatch>,
    pub extra: Option<ExtraConfig>,
}

impl ChatGPTClient {
    pub const PROMPTS: [PromptAction<'static>; 0] = [];

    fn auth_path(&self) -> PathBuf {
        resolve_auth_path(self.config.auth_file.as_deref())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Tokens {
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account_id: Option<String>,
}

fn resolve_auth_path(auth_file: Option<&str>) -> PathBuf {
    match auth_file {
        Some(path) => expand_home(path),
        None => Config::local_path(DEFAULT_AUTH_FILE),
    }
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

fn load_tokens(path: &std::path::Path) -> Option<Tokens> {
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

fn save_tokens(path: &std::path::Path, tokens: &Tokens) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let content = serde_json::to_string_pretty(tokens)?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Le fichier naît directement en 0600 (aucune fenêtre en 0644),
        // et un fichier existant trop permissif est resserré avant écriture.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(false).mode(0o600);
        let mut file = options.open(path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.set_len(0)?;
        file.write_all(content.as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, content)?;
    }
    Ok(())
}

fn jwt_payload(token: &str) -> Option<Value> {
    let segment = token.split('.').nth(1)?;
    let mut padded = segment.to_string();
    while padded.len() % 4 != 0 {
        padded.push('=');
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(segment)
        .or_else(|_| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &padded))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn access_token_expired(access_token: &str) -> bool {
    let Some(payload) = jwt_payload(access_token) else {
        return true;
    };
    let Some(exp) = payload["exp"].as_u64() else {
        return true;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    exp <= now + 60
}

fn account_id_from_id_token(id_token: &str) -> Option<String> {
    let payload = jwt_payload(id_token)?;
    payload["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .map(|v| v.to_string())
}

fn tokens_from_response(data: &Value, previous: Option<&Tokens>) -> Result<Tokens> {
    let access_token = data["access_token"]
        .as_str()
        .ok_or_else(|| anyhow!("Réponse OAuth invalide : jeton d’accès manquant"))?
        .to_string();
    let id_token = data["id_token"]
        .as_str()
        .map(|v| v.to_string())
        .or_else(|| previous.and_then(|t| t.id_token.clone()));
    let account_id = id_token
        .as_deref()
        .and_then(account_id_from_id_token)
        .or_else(|| data["account_id"].as_str().map(|v| v.to_string()))
        .or_else(|| previous.and_then(|t| t.account_id.clone()));
    Ok(Tokens {
        access_token,
        refresh_token: data["refresh_token"]
            .as_str()
            .map(|v| v.to_string())
            .or_else(|| previous.and_then(|t| t.refresh_token.clone())),
        id_token,
        account_id,
    })
}

async fn post_token_form(
    client: &reqwest::Client,
    params: &[(&str, &str)],
) -> Result<Value> {
    let res = client
        .post(TOKEN_URL)
        .header("Accept", "application/json")
        .form(params)
        .send()
        .await?;
    let status = res.status();
    let data: Value = res.json().await?;
    if !status.is_success() {
        catch_error(&data, status.as_u16())?;
        bail!("Échec de l’échange OAuth (statut {})", status.as_u16());
    }
    Ok(data)
}

async fn refresh_tokens(
    client: &reqwest::Client,
    path: &std::path::Path,
    tokens: &Tokens,
) -> Result<Tokens> {
    let refresh_token = tokens
        .refresh_token
        .as_deref()
        .ok_or_else(|| anyhow!("Aucun jeton de rafraîchissement disponible"))?;
    let data = post_token_form(
        client,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", CLIENT_ID),
            ("scope", "openid profile email offline_access"),
        ],
    )
    .await?;
    let new_tokens = tokens_from_response(&data, Some(tokens))?;
    save_tokens(path, &new_tokens)?;
    Ok(new_tokens)
}

fn random_bytes(n: usize) -> Result<Vec<u8>> {
    use rand::TryRngCore;
    let mut bytes = vec![0; n];
    rand::rngs::OsRng.try_fill_bytes(&mut bytes)?;
    Ok(bytes)
}

fn open_browser(url: &str) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

async fn login_flow(client: &reqwest::Client, path: &std::path::Path) -> Result<Tokens> {
    let listener = match tokio::net::TcpListener::bind("127.0.0.1:1455").await {
        Ok(l) => l,
        Err(_) => tokio::net::TcpListener::bind("127.0.0.1:0").await?,
    };
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/auth/callback");

    let verifier = URL_SAFE_NO_PAD.encode(random_bytes(32)?);
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(hasher.finalize());
    let state = hex_encode(&random_bytes(16)?);

    let enc = urlencoding::encode;
    let auth_url = format!(
        "{AUTH_URL}?client_id={}&response_type=code&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}&id_token_add_organizations=true",
        enc(CLIENT_ID),
        enc(&redirect_uri),
        enc("openid profile email offline_access"),
        enc(&challenge),
        enc(&state),
    );

    println!("Connexion à ChatGPT (OAuth) : ouverture du navigateur…");
    println!("Si le navigateur ne s’ouvre pas, ouvrez cette URL :\n{auth_url}");
    open_browser(&auth_url);

    let (mut socket, _) = listener.accept().await?;
    let mut buf = vec![0u8; 8192];
    let n = socket.read(&mut buf).await?;
    let request = String::from_utf8_lossy(&buf[..n]).to_string();
    let html = "<html><body style=\"font-family:sans-serif;text-align:center;padding:3rem\">\
                <h2>Authentification réussie</h2>\
                <p>Vous pouvez fermer cet onglet et retourner dans aichat.</p></body></html>";
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        html.len(),
        html
    );
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.shutdown().await;

    let query = request
        .split_whitespace()
        .nth(1)
        .and_then(|target| target.split('?').nth(1))
        .unwrap_or_default();
    let mut code = None;
    let mut returned_state = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(urlencoding::decode(v).unwrap_or_default().to_string()),
                "state" => returned_state = Some(v.to_string()),
                "error" => bail!("Erreur OAuth : {}", urlencoding::decode(v).unwrap_or_default()),
                _ => {}
            }
        }
    }
    if returned_state.as_deref() != Some(state.as_str()) {
        bail!("État OAuth invalide, connexion interrompue");
    }
    let code = code.ok_or_else(|| anyhow!("Code d’autorisation manquant"))?;

    let data = post_token_form(
        client,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect_uri),
            ("client_id", CLIENT_ID),
            ("code_verifier", &verifier),
        ],
    )
    .await?;
    let tokens = tokens_from_response(&data, None)?;
    save_tokens(path, &tokens)?;
    println!("✓ Connexion ChatGPT enregistrée dans '{}'.", path.display());
    Ok(tokens)
}

async fn ensure_tokens(client: &reqwest::Client, path: &std::path::Path) -> Result<Tokens> {
    if let Some(tokens) = load_tokens(path) {
        if !access_token_expired(&tokens.access_token) {
            return Ok(tokens);
        }
        if tokens.refresh_token.is_some() {
            match refresh_tokens(client, path, &tokens).await {
                Ok(new_tokens) => return Ok(new_tokens),
                Err(_) => {
                    // Jetons invalides : repartir sur un login complet.
                }
            }
        }
    }
    login_flow(client, path).await
}

/// Point d’entrée de la commande `--chatgpt-login`.
pub async fn login(global_config: &GlobalConfig) -> Result<()> {
    let auth_path = {
        let config = global_config.read();
        let mut path = Config::local_path(DEFAULT_AUTH_FILE);
        for client_config in &config.clients {
            if let ClientConfig::ChatGPTConfig(c) = client_config {
                path = resolve_auth_path(c.auth_file.as_deref());
                break;
            }
        }
        path
    };
    let reqwest_client = reqwest::Client::builder().build()?;
    login_flow(&reqwest_client, &auth_path).await?;
    Ok(())
}

fn build_responses_body(
    data: ChatCompletionsData,
    model: &Model,
) -> Value {
    let ChatCompletionsData {
        messages,
        functions,
        ..
    } = data;
    // Le backend Codex exige toujours un flux SSE : « stream » doit valoir true,
    // même pour un appel aichat non-streamé (la réponse est alors collectée).
    let stream = true;

    let mut instructions = String::new();
    let mut input: Vec<Value> = vec![];
    for message in messages {
        let Message { role, content } = message;
        match content {
            MessageContent::ToolCalls(MessageContentToolCalls { tool_results, .. }) => {
                for tool_result in &tool_results {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": tool_result.call.id,
                        "name": tool_result.call.name,
                        "arguments": tool_result.call.arguments.to_string(),
                    }));
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": tool_result.call.id,
                        "output": tool_result.output.to_string(),
                    }));
                }
            }
            _ => {
                let text = match &content {
                    MessageContent::Text(text) => strip_think_tag(text).to_string(),
                    _ => content.to_text(),
                };
                if role.is_system() {
                    if !instructions.is_empty() {
                        instructions.push_str("\n\n");
                    }
                    instructions.push_str(&text);
                } else {
                    let content_type = if role.is_assistant() {
                        "output_text"
                    } else {
                        "input_text"
                    };
                    input.push(json!({
                        "type": "message",
                        "role": role,
                        "content": [{"type": content_type, "text": text}],
                    }));
                }
            }
        }
    }

    let mut body = json!({
        "model": model.real_name(),
        "input": input,
        "stream": stream,
        "store": false,
    });
    if !instructions.is_empty() {
        body["instructions"] = json!(instructions);
    }
    if let Some(functions) = functions {
        let tools: Vec<Value> = functions
            .iter()
            .map(|f| {
                json!({
                    "type": "function",
                    "name": f.name,
                    "description": f.description,
                    "parameters": serde_json::to_value(&f.parameters).unwrap_or_default(),
                    "strict": false,
                })
            })
            .collect();
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
        body["parallel_tool_calls"] = json!(true);
    }
    body
}

#[derive(Default)]
struct CollectState {
    text: String,
    calls: Vec<ToolCall>,
    id: Option<String>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

fn handle_responses_event(
    data: &Value,
    state: &mut CollectState,
    on_text: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<bool> {
    let event_type = data["type"].as_str().unwrap_or_default();
    match event_type {
        "response.output_text.delta" => {
            if let Some(delta) = data["delta"].as_str() {
                state.text.push_str(delta);
                on_text(delta)?;
            }
        }
        "response.output_item.added" => {
            let item = &data["item"];
            if item["type"] == "function_call" {
                state.calls.push(ToolCall::new(
                    item["name"].as_str().unwrap_or_default().to_string(),
                    json!({}),
                    item["call_id"].as_str().map(|v| v.to_string()),
                ));
            }
        }
        "response.function_call_arguments.delta" => {
            if let (Some(last), Some(delta)) = (state.calls.last_mut(), data["delta"].as_str()) {
                let mut args_text = last.arguments.to_string();
                if args_text == "{}" {
                    args_text.clear();
                }
                args_text.push_str(delta);
                if let Ok(parsed) = args_text.parse::<Value>() {
                    last.arguments = parsed;
                } else {
                    last.arguments = json!({});
                }
            }
        }
        "response.output_item.done" => {
            let item = &data["item"];
            if item["type"] == "function_call" {
                let name = item["name"].as_str().unwrap_or_default().to_string();
                let call_id = item["call_id"].as_str().map(|v| v.to_string());
                let arguments: Value = item["arguments"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or_else(|| json!({}));
                if let Some(existing) = state
                    .calls
                    .iter_mut()
                    .rev()
                    .find(|c| c.name == name && c.id == call_id)
                {
                    existing.arguments = arguments;
                } else {
                    state.calls.push(ToolCall::new(name, arguments, call_id));
                }
            }
        }
        "response.completed" => {
            let response = &data["response"];
            state.id = response["id"].as_str().map(|v| v.to_string());
            state.input_tokens = response["usage"]["input_tokens"].as_u64();
            state.output_tokens = response["usage"]["output_tokens"].as_u64();
        }
        "error" | "response.failed" => {
            let message = data["error"]["message"]
                .as_str()
                .or_else(|| data["message"].as_str())
                .unwrap_or("Erreur inconnue du backend ChatGPT");
            bail!("{message}");
        }
        _ => {}
    }
    Ok(false)
}

async fn send_responses_streaming(
    builder: reqwest::RequestBuilder,
    mut on_text: impl FnMut(&str) -> Result<()>,
) -> Result<CollectState> {
    use futures_util::StreamExt;

    let mut state = CollectState::default();
    // Le backend ChatGPT ne garantit pas « content-type: text/event-stream » :
    // on parse donc le flux SSE nous-mêmes, quel que soit cet en-tête.
    let response = builder.send().await?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        if let Ok(data) = serde_json::from_str::<Value>(&text) {
            catch_error(&data, status.as_u16())?;
        }
        bail!("Données de réponse invalides : {text} (statut : {})", status.as_u16());
    }

    fn dispatch(
        data_lines: &mut Vec<String>,
        state: &mut CollectState,
        on_text: &mut dyn FnMut(&str) -> Result<()>,
    ) -> Result<bool> {
        if data_lines.is_empty() {
            return Ok(false);
        }
        let data = data_lines.join("\n");
        data_lines.clear();
        if data == "[DONE]" {
            return Ok(true);
        }
        if let Ok(parsed) = serde_json::from_str::<Value>(&data) {
            handle_responses_event(&parsed, state, on_text)?;
        }
        Ok(false)
    }

    let mut stream = response.bytes_stream();
    let mut byte_buffer: Vec<u8> = vec![];
    let mut data_lines: Vec<String> = vec![];
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        byte_buffer.extend_from_slice(&chunk);
        while let Some(pos) = byte_buffer.iter().position(|b| *b == b'\n') {
            let line_bytes: Vec<u8> = byte_buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line_bytes);
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if dispatch(&mut data_lines, &mut state, &mut on_text)? {
                    return Ok(state);
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                data_lines.push(data.strip_prefix(' ').unwrap_or(data).to_string());
            }
        }
    }
    dispatch(&mut data_lines, &mut state, &mut on_text)?;
    Ok(state)
}

async fn prepare_request(
    self_: &ChatGPTClient,
    client: &reqwest::Client,
    data: ChatCompletionsData,
) -> Result<reqwest::RequestBuilder> {
    let tokens = ensure_tokens(client, &self_.auth_path()).await?;
    let mut request_data = RequestData::new(API_URL, build_responses_body(data, self_.model()));
    request_data.bearer_auth(tokens.access_token.clone());
    if let Some(account_id) = &tokens.account_id {
        request_data.header("ChatGPT-Account-Id", account_id);
    }
    request_data.header("OpenAI-Beta", "responses=experimental");
    request_data.header("originator", "aichat");
    Ok(self_.request_builder(client, request_data))
}

#[async_trait::async_trait]
impl Client for ChatGPTClient {
    client_common_fns!();

    async fn chat_completions_inner(
        &self,
        client: &reqwest::Client,
        data: ChatCompletionsData,
    ) -> Result<ChatCompletionsOutput> {
        let builder = prepare_request(self, client, data).await?;
        let state = send_responses_streaming(builder, |_| Ok(())).await?;
        if state.text.is_empty() && state.calls.is_empty() {
            bail!("Données de réponse invalides du backend ChatGPT");
        }
        Ok(ChatCompletionsOutput {
            text: state.text,
            tool_calls: state.calls,
            id: state.id,
            input_tokens: state.input_tokens,
            output_tokens: state.output_tokens,
        })
    }

    async fn chat_completions_streaming_inner(
        &self,
        client: &reqwest::Client,
        handler: &mut SseHandler,
        data: ChatCompletionsData,
    ) -> Result<()> {
        let builder = prepare_request(self, client, data).await?;
        let state = send_responses_streaming(builder, |text| handler.text(text)).await?;
        for call in state.calls {
            handler.tool_call(call)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_tokens_creates_file_with_0600() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("aichat-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("chatgpt-auth.json");
            let tokens = Tokens {
                access_token: "jeton".to_string(),
                ..Default::default()
            };
            save_tokens(&path, &tokens).unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);

            // Un fichier existant trop permissif est resserré à la sauvegarde suivante.
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            save_tokens(&path, &tokens).unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);

            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
