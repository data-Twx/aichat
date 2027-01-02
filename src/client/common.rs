use super::*;

use crate::{
    config::{Config, GlobalConfig, Input},
    function::{
        eval_tool_calls_async, eval_tool_calls_with_progres, FunctionDeclaration, ToolCall,
        ToolResult,
    },
    render::render_stream,
    utils::*,
};

use anyhow::{bail, Context, Result};
use fancy_regex::Regex;
use indexmap::IndexMap;
use inquire::{
    list_option::ListOption, required, validator::Validation, MultiSelect, Select, Text,
};
use reqwest::{Client as ReqwestClient, RequestBuilder};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;

const MODELS_YAML: &str = include_str!("../../models.yaml");

pub static ALL_PROVIDER_MODELS: LazyLock<Vec<ProviderModels>> = LazyLock::new(|| {
    Config::loal_models_override()
        .ok()
        .unwrap_or_else(|| serde_yaml::from_str(MODELS_YAML).unwrap())
});

static EMBEDDING_MODEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"((^|/)(bge-|e5-|uae-|gte-|text-)|embed|multilingual|minilm)").unwrap()
});

static ESCAPE_SLASH_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?<!\\)/").unwrap());

#[async_trait::async_trait]
pub trait Client: Sync + Send {
    fn global_config(&self) -> &GlobalConfig;

    fn extra_config(&self) -> Option<&ExtraConfig>;

    fn patch_config(&self) -> Option<&RequestPatch>;

    fn name(&self) -> &str;

    fn model(&self) -> &Model;

    fn model_mut(&mut self) -> &mut Model;

    fn build_client(&self) -> Result<ReqwestClient> {
        let mut builder = ReqwestClient::builder();
        let extra = self.extra_config();
        let timeout = extra.and_then(|v| v.connect_timeout).unwrap_or(10);
        if let Some(proxy) = extra.and_then(|v| v.proxy.as_deref()) {
            builder = set_proxy(builder, proxy)?;
        }
        if let Some(user_agent) = self.global_config().read().user_agent.as_ref() {
            builder = builder.user_agent(user_agent);
        }
        let client = builder
            .connect_timeout(Duration::from_secs(timeout))
            .build()
            .with_context(|| "Échec de la création du client")?;
        Ok(client)
    }

    async fn chat_completions(&self, input: Input) -> Result<ChatCompletionsOutput> {
        if self.global_config().read().dry_run {
            let content = input.echo_messages();
            return Ok(ChatCompletionsOutput::new(&content));
        }
        let client = self.build_client()?;
        let data = input.prepare_completion_data(self.model(), false)?;
        self.chat_completions_inner(&client, data)
            .await
            .with_context(|| "Échec de l’appel à l’API chat-completions")
    }

    async fn chat_completions_streaming(
        &self,
        input: &Input,
        handler: &mut SseHandler,
    ) -> Result<()> {
        let abort_signal = handler.abort();
        let input = input.clone();
        tokio::select! {
            ret = async {
                if self.global_config().read().dry_run {
                    let content = input.echo_messages();
                    handler.text(&content)?;
                    return Ok(());
                }
                let client = self.build_client()?;
                let data = input.prepare_completion_data(self.model(), true)?;
                self.chat_completions_streaming_inner(&client, handler, data).await
            } => {
                handler.done();
                ret.with_context(|| "Échec de l’appel à l’API chat-completions")
            }
            _ = wait_abort_signal(&abort_signal) => {
                handler.done();
                Ok(())
            },
        }
    }

    async fn embeddings(&self, data: &EmbeddingsData) -> Result<Vec<Vec<f32>>> {
        let client = self.build_client()?;
        self.embeddings_inner(&client, data)
            .await
            .context("Échec de l’appel à l’API embeddings")
    }

    async fn rerank(&self, data: &RerankData) -> Result<RerankOutput> {
        let client = self.build_client()?;
        self.rerank_inner(&client, data)
            .await
            .context("Échec de l’appel à l’API rerank")
    }

    async fn chat_completions_inner(
        &self,
        client: &ReqwestClient,
        data: ChatCompletionsData,
    ) -> Result<ChatCompletionsOutput>;

    async fn chat_completions_streaming_inner(
        &self,
        client: &ReqwestClient,
        handler: &mut SseHandler,
        data: ChatCompletionsData,
    ) -> Result<()>;

    async fn embeddings_inner(
        &self,
        _client: &ReqwestClient,
        _data: &EmbeddingsData,
    ) -> Result<EmbeddingsOutput> {
        bail!("Le client ne prend pas en charge l’API embeddings")
    }

    async fn rerank_inner(
        &self,
        _client: &ReqwestClient,
        _data: &RerankData,
    ) -> Result<RerankOutput> {
        bail!("Le client ne prend pas en charge l’API rerank")
    }

    fn request_builder(
        &self,
        client: &reqwest::Client,
        mut request_data: RequestData,
    ) -> RequestBuilder {
        self.patch_request_data(&mut request_data);
        request_data.into_builder(client)
    }

    fn patch_request_data(&self, request_data: &mut RequestData) {
        let model_type = self.model().model_type();
        if let Some(patch) = self.model().patch() {
            request_data.apply_patch(patch.clone());
        }

        let patch_map = std::env::var(get_env_name(&format!(
            "patch_{}_{}",
            self.model().client_name(),
            model_type.api_name(),
        )))
        .ok()
        .and_then(|v| serde_json::from_str(&v).ok())
        .or_else(|| {
            self.patch_config()
                .and_then(|v| model_type.extract_patch(v))
                .cloned()
        });
        let patch_map = match patch_map {
            Some(v) => v,
            _ => return,
        };
        for (key, patch) in patch_map {
            let key = ESCAPE_SLASH_RE.replace_all(&key, r"\/");
            if let Ok(regex) = Regex::new(&format!("^({key})$")) {
                if let Ok(true) = regex.is_match(self.model().name()) {
                    request_data.apply_patch(patch);
                    return;
                }
            }
        }
    }
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self::OpenAIConfig(OpenAIConfig::default())
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtraConfig {
    pub proxy: Option<String>,
    pub connect_timeout: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct RequestPatch {
    pub chat_completions: Option<ApiPatch>,
    pub embeddings: Option<ApiPatch>,
    pub rerank: Option<ApiPatch>,
}

pub type ApiPatch = IndexMap<String, Value>;

pub struct RequestData {
    pub url: String,
    pub headers: IndexMap<String, String>,
    pub body: Value,
}

impl RequestData {
    pub fn new<T>(url: T, body: Value) -> Self
    where
        T: std::fmt::Display,
    {
        Self {
            url: url.to_string(),
            headers: Default::default(),
            body,
        }
    }

    pub fn bearer_auth<T>(&mut self, auth: T)
    where
        T: std::fmt::Display,
    {
        self.headers
            .insert("authorization".into(), format!("Bearer {auth}"));
    }

    pub fn header<K, V>(&mut self, key: K, value: V)
    where
        K: std::fmt::Display,
        V: std::fmt::Display,
    {
        self.headers.insert(key.to_string(), value.to_string());
    }

    pub fn into_builder(self, client: &ReqwestClient) -> RequestBuilder {
        let RequestData { url, headers, body } = self;
        debug!("Request {url} {body}");

        let mut builder = client.post(url);
        for (key, value) in headers {
            builder = builder.header(key, value);
        }
        builder = builder.json(&body);
        builder
    }

    pub fn apply_patch(&mut self, patch: Value) {
        if let Some(patch_url) = patch["url"].as_str() {
            self.url = patch_url.into();
        }
        if let Some(patch_body) = patch.get("body") {
            json_patch::merge(&mut self.body, patch_body)
        }
        if let Some(patch_headers) = patch["headers"].as_object() {
            for (key, value) in patch_headers {
                if let Some(value) = value.as_str() {
                    self.header(key, value)
                } else if value.is_null() {
                    self.headers.swap_remove(key);
                }
            }
        }
    }
}

#[derive(Debug)]
pub struct ChatCompletionsData {
    pub messages: Vec<Message>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub functions: Option<Vec<FunctionDeclaration>>,
    pub stream: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ChatCompletionsOutput {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub id: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

impl ChatCompletionsOutput {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            ..Default::default()
        }
    }
}

#[derive(Debug)]
pub struct EmbeddingsData {
    pub texts: Vec<String>,
    pub query: bool,
}

impl EmbeddingsData {
    pub fn new(texts: Vec<String>, query: bool) -> Self {
        Self { texts, query }
    }
}

pub type EmbeddingsOutput = Vec<Vec<f32>>;

#[derive(Debug)]
pub struct RerankData {
    pub query: String,
    pub documents: Vec<String>,
    pub top_n: usize,
}

impl RerankData {
    pub fn new(query: String, documents: Vec<String>, top_n: usize) -> Self {
        Self {
            query,
            documents,
            top_n,
        }
    }
}

pub type RerankOutput = Vec<RerankResult>;

#[derive(Debug, Deserialize)]
pub struct RerankResult {
    pub index: usize,
    pub relevance_score: f64,
}

pub type PromptAction<'a> = (&'a str, &'a str, Option<&'a str>);

pub async fn create_config(
    prompts: &[PromptAction<'static>],
    client: &str,
) -> Result<(String, Value)> {
    let mut config = json!({
        "type": client,
    });
    for (key, desc, help_message) in prompts {
        let env_name = format!("{client}_{key}").to_ascii_uppercase();
        let required = std::env::var(&env_name).is_err();
        let value = prompt_input_string(desc, required, *help_message)?;
        if !value.is_empty() {
            config[key] = value.into();
        }
    }
    let model = set_client_models_config(&mut config, client).await?;
    let clients = json!(vec![config]);
    Ok((model, clients))
}

pub async fn create_openai_compatible_client_config(
    client: &str,
) -> Result<Option<(String, Value)>> {
    let api_base = super::OPENAI_COMPATIBLE_PROVIDERS
        .into_iter()
        .find(|(name, _)| client == *name)
        .map(|(_, api_base)| api_base)
        .unwrap_or("http(s)://{API_ADDR}/v1");

    let name = if client == OpenAICompatibleClient::NAME {
        let value = prompt_input_string("Provider Name", true, None)?;
        value.replace(' ', "-")
    } else {
        client.to_string()
    };

    let mut config = json!({
        "type": OpenAICompatibleClient::NAME,
        "name": &name,
    });

    let api_base = if api_base.contains('{') {
        prompt_input_string("API Base", true, Some(&format!("e.g. {api_base}")))?
    } else {
        api_base.to_string()
    };
    config["api_base"] = api_base.into();

    let api_key = prompt_input_string("API Key", false, None)?;
    if !api_key.is_empty() {
        config["api_key"] = api_key.into();
    }

    let model = set_client_models_config(&mut config, &name).await?;
    let clients = json!(vec![config]);
    Ok(Some((model, clients)))
}

pub async fn call_chat_completions(
    input: &Input,
    print: bool,
    extract_code: bool,
    client: &dyn Client,
    abort_signal: AbortSignal,
) -> Result<(String, Vec<ToolResult>)> {
    let ret = abortable_run_with_spinner(
        client.chat_completions(input.clone()),
        "Génération",
        abort_signal.clone(),
    )
    .await;

    match ret {
        Ok(ret) => {
            let ChatCompletionsOutput {
                mut text,
                mut tool_calls,
                ..
            } = ret;
            if tool_calls.is_empty() {
                tool_calls = rattraper_appels_texte(&text, &input.tools_autorises());
            }
            if !text.is_empty() && tool_calls.is_empty() {
                if extract_code {
                    text = extract_code_block(&strip_think_tag(&text)).to_string();
                }
                if print {
                    client.global_config().read().print_markdown(&text)?;
                }
            }
            Ok((text, eval_tool_calls_async(client.global_config(), tool_calls, abort_signal).await?))
        }
        Err(err) => Err(err),
    }
}

pub async fn call_chat_completions_streaming(
    input: &Input,
    client: &dyn Client,
    abort_signal: AbortSignal,
) -> Result<(String, Vec<ToolResult>)> {
    let (tx, rx) = unbounded_channel();
    let mut handler = SseHandler::new(tx, abort_signal.clone());

    let (send_ret, render_ret) = tokio::join!(
        client.chat_completions_streaming(input, &mut handler),
        render_stream(rx, client.global_config(), abort_signal.clone()),
    );

    if handler.abort().aborted() {
        bail!("Interrompu.");
    }

    render_ret?;

    let (text, mut tool_calls) = handler.take();
    if tool_calls.is_empty() {
        tool_calls = rattraper_appels_texte(&text, &input.tools_autorises());
    }
    match send_ret {
        Ok(_) => {
            if !text.is_empty() && !text.ends_with('\n') {
                println!();
            }
            Ok((text, eval_tool_calls_async(client.global_config(), tool_calls, abort_signal).await?))
        }
        Err(err) => {
            if !text.is_empty() {
                println!();
            }
            Err(err)
        }
    }
}

/// Progression envoyée au TUI pendant un tour : ligne terminée ou fragment en cours.
#[derive(Debug, Clone)]
pub enum Progres {
    Ligne(String),
    Partiel(String),
}

type Canal = tokio::sync::mpsc::UnboundedSender<Progres>;

/// Débit estimé de la dernière génération en tokens/s (≈ 4 caractères par token).
pub static DEBIT_DERNIER: Mutex<Option<f64>> = Mutex::new(None);

/// Streaming pour le TUI : raisonnement et réponse arrivent au fil de la génération.
pub async fn call_chat_completions_live(
    input: &Input,
    client: &dyn Client,
    abort_signal: AbortSignal,
    progres: Canal,
) -> Result<(String, Vec<ToolResult>)> {
    let (tx, mut rx) = unbounded_channel();
    let mut handler = SseHandler::new(tx, abort_signal.clone());

    let envoi = async move {
        let ret = client.chat_completions_streaming(input, &mut handler).await;
        let aborted = handler.abort().aborted();
        (ret, aborted, handler.take())
    };
    let debut = std::time::Instant::now();
    let transmission = async {
        let mut flux = FluxDirect::default();
        let mut octets: usize = 0;
        while let Some(evt) = rx.recv().await {
            if let SseEvent::Text(texte) = evt {
                octets += texte.len();
                flux.recevoir(&texte, &progres);
            }
        }
        flux.terminer(&progres);
        let secondes = debut.elapsed().as_secs_f64();
        if octets > 0 && secondes > 0.0 {
            if let Ok(mut debit) = DEBIT_DERNIER.lock() {
                *debit = Some((octets as f64 / 4.0) / secondes);
            }
        }
    };

    let ((ret, aborted, (text, mut tool_calls)), _) = tokio::join!(envoi, transmission);
    if aborted {
        bail!("Interrompu.");
    }
    ret?;
    if tool_calls.is_empty() {
        tool_calls = rattraper_appels_texte(&text, &input.tools_autorises());
    }
    Ok((
        text,
        eval_tool_calls_with_progres(client.global_config(), tool_calls, Some(progres), abort_signal).await?,
    ))
}

/// Rattrape les appels d’outils écrits en texte brut (JSON, ```json ou <tool_call>) par certains
/// modèles locaux lorsque le serveur d’inférence n’a pas rempli `tool_calls`.
/// Seuls les outils explicitement autorisés pour le rôle/agent actif sont retenus.
pub(crate) fn rattraper_appels_texte(
    texte: &str,
    autorises: &std::collections::HashSet<String>,
) -> Vec<ToolCall> {
    if autorises.is_empty() {
        return vec![];
    }
    let propre = strip_think_tag(texte);
    let propre = propre.trim();
    if propre.is_empty() {
        return vec![];
    }

    // 1. Balises dédiées <tool_call>…</tool_call> ou <function_call>…</function_call>.
    let mut appels = vec![];
    for (ouvrante, fermante) in [("<tool_call>", "</tool_call>"), ("<function_call>", "</function_call>")] {
        let mut reste = propre;
        while let Some(debut) = reste.find(ouvrante) {
            let apres = &reste[debut + ouvrante.len()..];
            let Some(fin) = apres.find(fermante) else {
                break;
            };
            collecter_json_appels(apres[..fin].trim(), autorises, &mut appels);
            reste = &apres[fin + fermante.len()..];
        }
    }
    if !appels.is_empty() {
        return numeroter_appels_rattrapes(appels);
    }

    // 2. Objet ou tableau JSON nu couvrant toute la réponse.
    if (propre.starts_with('{') && propre.ends_with('}'))
        || (propre.starts_with('[') && propre.ends_with(']'))
    {
        collecter_json_appels(propre, autorises, &mut appels);
        if !appels.is_empty() {
            return numeroter_appels_rattrapes(appels);
        }
    }

    // 3. Bloc Markdown ```json / ```tool_call accompagné d’une courte annonce (pas un long exposé).
    let mut hors_bloc = String::new();
    let mut dans_bloc = false;
    let mut bloc_courant = String::new();
    let mut blocs_candidats = vec![];
    for ligne in propre.lines() {
        let t = ligne.trim_start();
        if let Some(etiquette) = t.strip_prefix("```") {
            if dans_bloc {
                blocs_candidats.push(std::mem::take(&mut bloc_courant));
            } else {
                let tag = etiquette.trim().to_ascii_lowercase();
                if !matches!(tag.as_str(), "" | "json" | "tool_call" | "tool") {
                    dans_bloc = true;
                    bloc_courant.clear();
                    continue;
                }
            }
            dans_bloc = !dans_bloc;
        } else if dans_bloc {
            bloc_courant.push_str(ligne);
            bloc_courant.push('\n');
        } else {
            hors_bloc.push_str(ligne);
            hors_bloc.push('\n');
        }
    }
    if hors_bloc.trim().chars().count() <= 240 {
        for candidat in blocs_candidats {
            collecter_json_appels(candidat.trim(), autorises, &mut appels);
        }
    }
    numeroter_appels_rattrapes(appels)
}

fn collecter_json_appels(
    candidat: &str,
    autorises: &std::collections::HashSet<String>,
    sortie: &mut Vec<ToolCall>,
) {
    let Ok(valeur) = serde_json::from_str::<Value>(candidat) else {
        return;
    };
    match valeur {
        Value::Array(items) => {
            for item in items {
                if let Some(appel) = convertir_objet_appel(&item, autorises) {
                    sortie.push(appel);
                }
            }
        }
        Value::Object(_) => {
            if let Some( liste ) = valeur.get("tool_calls").and_then(|v| v.as_array()) {
                for item in liste {
                    if let Some(appel) = convertir_objet_appel(item, autorises) {
                        sortie.push(appel);
                    }
                }
            } else if let Some(appel) = convertir_objet_appel(&valeur, autorises) {
                sortie.push(appel);
            }
        }
        _ => {}
    }
}

fn convertir_objet_appel(
    valeur: &Value,
    autorises: &std::collections::HashSet<String>,
) -> Option<ToolCall> {
    let objet = valeur.as_object()?;
    let cible = objet
        .get("function")
        .and_then(|v| v.as_object())
        .unwrap_or(objet);
    let nom = cible
        .get("name")
        .or_else(|| cible.get("tool"))
        .or_else(|| cible.get("tool_name"))
        .and_then(|v| v.as_str())?;
    if !autorises.contains(nom) {
        return None;
    }
    let arguments_bruts = cible
        .get("arguments")
        .or_else(|| cible.get("parameters"))
        .or_else(|| cible.get("args"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let arguments = match arguments_bruts {
        Value::Object(_) => arguments_bruts,
        Value::String(texte) => serde_json::from_str::<Value>(&texte).ok().filter(|v| v.is_object())?,
        Value::Null => json!({}),
        _ => return None,
    };
    let id = objet
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Some(ToolCall::new(nom.to_string(), arguments, id))
}

fn numeroter_appels_rattrapes(mut appels: Vec<ToolCall>) -> Vec<ToolCall> {
    for (i, appel) in appels.iter_mut().enumerate() {
        if appel.id.is_none() {
            appel.id = Some(format!("texte_call_{}", i + 1));
        }
    }
    appels
}

const BALISE_RAISONNEMENT: &str = "<think>";
const BALISE_FIN_RAISONNEMENT: &str = "</think>";

/// Mise en forme en direct du flux : raisonnement encadré, réponse ligne à ligne, code encadré.
#[derive(Default)]
struct FluxDirect {
    attente: String,
    ligne: String,
    en_raisonnement: bool,
    raisonnement_annonce: bool,
    reponse_commencee: bool,
    en_code: bool,
}

impl FluxDirect {
    fn recevoir(&mut self, texte: &str, canal: &Canal) {
        self.attente.push_str(texte);
        loop {
            let balise = if self.en_raisonnement {
                BALISE_FIN_RAISONNEMENT
            } else {
                BALISE_RAISONNEMENT
            };
            if let Some(pos) = self.attente.find(balise) {
                let avant: String = self.attente.drain(..pos).collect();
                self.traiter(&avant, canal);
                self.attente.drain(..balise.len());
                self.terminer_ligne(canal);
                self.en_raisonnement = !self.en_raisonnement;
                continue;
            }
            // Garder la fin du texte si elle peut être le début d'une balise coupée.
            let coupure = self
                .attente
                .rfind('<')
                .filter(|&i| balise.starts_with(&self.attente[i..]))
                .unwrap_or(self.attente.len());
            let avant: String = self.attente.drain(..coupure).collect();
            self.traiter(&avant, canal);
            break;
        }
    }

    fn terminer(&mut self, canal: &Canal) {
        let reste: String = std::mem::take(&mut self.attente);
        self.traiter(&reste, canal);
        self.terminer_ligne(canal);
    }

    fn traiter(&mut self, morceau: &str, canal: &Canal) {
        for segment in morceau.split_inclusive('\n') {
            self.ligne.push_str(segment);
            if self.ligne.ends_with('\n') {
                let complete = self.ligne.trim_end_matches('\n').to_string();
                self.ligne.clear();
                self.emettre_ligne(&complete, canal);
            }
        }
        self.emettre_partiel(canal);
    }

    fn terminer_ligne(&mut self, canal: &Canal) {
        if !self.ligne.is_empty() {
            let complete = std::mem::take(&mut self.ligne);
            self.emettre_ligne(&complete, canal);
        }
    }

    fn annoncer_raisonnement(&mut self, canal: &Canal) {
        if !self.raisonnement_annonce {
            self.raisonnement_annonce = true;
            let _ = canal.send(Progres::Ligne("🧠 Raisonnement".to_string()));
        }
    }

    fn prefixer(&mut self, texte: &str) -> String {
        let prefixe = if self.reponse_commencee { "" } else { "aichat> " };
        self.reponse_commencee = true;
        format!("{prefixe}{texte}")
    }

    fn emettre_ligne(&mut self, ligne: &str, canal: &Canal) {
        if self.en_raisonnement {
            self.annoncer_raisonnement(canal);
            if !ligne.trim().is_empty() {
                let _ = canal.send(Progres::Ligne(format!("▏ {ligne}")));
            }
            return;
        }
        if ligne.trim_start().starts_with("```") {
            let texte = if self.en_code {
                self.en_code = false;
                "└".to_string()
            } else {
                self.en_code = true;
                let langue = ligne.trim().trim_start_matches('`').trim();
                if langue.is_empty() {
                    "┌ code".to_string()
                } else {
                    format!("┌ code {langue}")
                }
            };
            let texte = self.prefixer(&texte);
            let _ = canal.send(Progres::Ligne(texte));
            return;
        }
        if !self.reponse_commencee && ligne.trim().is_empty() {
            return;
        }
        let corps = if self.en_code {
            format!("│ {ligne}")
        } else {
            ligne.to_string()
        };
        let texte = self.prefixer(&corps);
        let _ = canal.send(Progres::Ligne(texte));
    }

    fn emettre_partiel(&self, canal: &Canal) {
        if self.ligne.is_empty() {
            return;
        }
        if self.en_raisonnement {
            let _ = canal.send(Progres::Partiel(format!("▏ {}", self.ligne)));
            return;
        }
        if !self.reponse_commencee && self.ligne.trim().is_empty() {
            return;
        }
        let corps = if self.en_code {
            format!("│ {}", self.ligne)
        } else {
            self.ligne.clone()
        };
        let prefixe = if self.reponse_commencee { "" } else { "aichat> " };
        let _ = canal.send(Progres::Partiel(format!("{prefixe}{corps}")));
    }
}

pub fn noop_prepare_embeddings<T>(_client: &T, _data: &EmbeddingsData) -> Result<RequestData> {
    bail!("Le client ne prend pas en charge l’API embeddings")
}

pub async fn noop_embeddings(_builder: RequestBuilder, _model: &Model) -> Result<EmbeddingsOutput> {
    bail!("Le client ne prend pas en charge l’API embeddings")
}

pub fn noop_prepare_rerank<T>(_client: &T, _data: &RerankData) -> Result<RequestData> {
    bail!("Le client ne prend pas en charge l’API rerank")
}

pub async fn noop_rerank(_builder: RequestBuilder, _model: &Model) -> Result<RerankOutput> {
    bail!("Le client ne prend pas en charge l’API rerank")
}

pub fn catch_error(data: &Value, status: u16) -> Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    debug!("Invalid response, status: {status}, data: {data}");
    if let Some(error) = data["error"].as_object() {
        if let (Some(typ), Some(message)) = (
            json_str_from_map(error, "type"),
            json_str_from_map(error, "message"),
        ) {
            bail!("{message} (type: {typ})");
        } else if let (Some(typ), Some(message)) = (
            json_str_from_map(error, "code"),
            json_str_from_map(error, "message"),
        ) {
            bail!("{message} (code: {typ})");
        }
    } else if let Some(error) = data["errors"][0].as_object() {
        if let (Some(code), Some(message)) = (
            error.get("code").and_then(|v| v.as_u64()),
            json_str_from_map(error, "message"),
        ) {
            bail!("{message} (status: {code})")
        }
    } else if let Some(error) = data[0]["error"].as_object() {
        if let (Some(status), Some(message)) = (
            json_str_from_map(error, "status"),
            json_str_from_map(error, "message"),
        ) {
            bail!("{message} (status: {status})")
        }
    } else if let (Some(detail), Some(status)) = (data["detail"].as_str(), data["status"].as_i64())
    {
        bail!("{detail} (status: {status})");
    } else if let Some(error) = data["error"].as_str() {
        bail!("{error}");
    } else if let Some(message) = data["message"].as_str() {
        bail!("{message}");
    }
    bail!("Données de réponse invalides : {data} (statut : {status})");
}

pub fn json_str_from_map<'a>(
    map: &'a serde_json::Map<String, Value>,
    field_name: &str,
) -> Option<&'a str> {
    map.get(field_name).and_then(|v| v.as_str())
}

async fn set_client_models_config(client_config: &mut Value, client: &str) -> Result<String> {
    if let Some(provider) = ALL_PROVIDER_MODELS.iter().find(|v| v.provider == client) {
        let models: Vec<String> = provider
            .models
            .iter()
            .filter(|v| v.model_type == "chat")
            .map(|v| v.name.clone())
            .collect();
        let model_name = select_model(models)?;
        return Ok(format!("{client}:{model_name}"));
    }
    let mut model_names = vec![];
    if let (Some(true), Some(api_base), api_key) = (
        client_config["type"]
            .as_str()
            .map(|v| v == OpenAICompatibleClient::NAME),
        client_config["api_base"].as_str(),
        client_config["api_key"]
            .as_str()
            .map(|v| v.to_string())
            .or_else(|| {
                let env_name = format!("{client}_api_key").to_ascii_uppercase();
                std::env::var(&env_name).ok()
            }),
    ) {
        match abortable_run_with_spinner(
            fetch_models(api_base, api_key.as_deref()),
            "Fetching models",
            create_abort_signal(),
        )
        .await
        {
            Ok(fetched_models) => {
                model_names = MultiSelect::new("LLMs to include (required):", fetched_models)
                    .with_validator(|list: &[ListOption<&String>]| {
                        if list.is_empty() {
                            Ok(Validation::Invalid(
                                "At least one item must be selected".into(),
                            ))
                        } else {
                            Ok(Validation::Valid)
                        }
                    })
                    .prompt()?;
            }
            Err(err) => {
                eprintln!("✗ Fetch models failed: {err}");
            }
        }
    }
    if model_names.is_empty() {
        model_names = prompt_input_string(
            "LLMs to add",
            true,
            Some("Separated by commas, e.g. llama3.3,qwen2.5"),
        )?
        .split(',')
        .filter_map(|v| {
            let v = v.trim();
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        })
        .collect::<Vec<_>>();
    }
    if model_names.is_empty() {
        bail!("Aucun modèle");
    }
    let models: Vec<Value> = model_names
        .iter()
        .map(|v| {
            let l = v.to_lowercase();
            if l.contains("rank") {
                json!({
                    "name": v,
                    "type": "reranker",
                })
            } else if let Ok(true) = EMBEDDING_MODEL_RE.is_match(&l) {
                json!({
                    "name": v,
                    "type": "embedding",
                    "default_chunk_size": 1000,
                    "max_batch_size": 100
                })
            } else if v.contains("vision") {
                json!({
                    "name": v,
                    "supports_vision": true
                })
            } else {
                json!({
                    "name": v,
                })
            }
        })
        .collect();
    client_config["models"] = models.into();
    let model_name = select_model(model_names)?;
    Ok(format!("{client}:{model_name}"))
}

fn select_model(model_names: Vec<String>) -> Result<String> {
    if model_names.is_empty() {
        bail!("Aucun modèle");
    }
    let model = if model_names.len() == 1 {
        model_names[0].clone()
    } else {
        Select::new("Default Model (required):", model_names).prompt()?
    };
    Ok(model)
}

fn prompt_input_string(
    desc: &str,
    required: bool,
    help_message: Option<&str>,
) -> anyhow::Result<String> {
    let desc = if required {
        format!("{desc} (required):")
    } else {
        format!("{desc} (optional):")
    };
    let mut text = Text::new(&desc);
    if required {
        text = text.with_validator(required!("This field is required"))
    }
    if let Some(help_message) = help_message {
        text = text.with_help_message(help_message);
    }
    let text = text.prompt()?;
    Ok(text)
}

#[cfg(test)]
mod tests_reflexion {
    use super::*;

    fn recevoir_tout(morceaux: &[&str]) -> Vec<Progres> {
        let (tx, mut rx) = unbounded_channel();
        let mut flux = FluxDirect::default();
        for morceau in morceaux {
            flux.recevoir(morceau, &tx);
        }
        flux.terminer(&tx);
        drop(tx);
        let mut recus = vec![];
        while let Ok(evt) = rx.try_recv() {
            recus.push(evt);
        }
        recus
    }

    fn lignes(recus: &[Progres]) -> Vec<String> {
        recus
            .iter()
            .filter_map(|evt| match evt {
                Progres::Ligne(ligne) => Some(ligne.clone()),
                Progres::Partiel(_) => None,
            })
            .collect()
    }

    #[test]
    fn reasoning_then_answer_are_framed() {
        let recus = recevoir_tout(&[
            "<think>\nJe lis",
            " le fichier\n</think>\n\nVoici",
            " la réponse\n",
        ]);
        assert_eq!(
            lignes(&recus),
            vec!["🧠 Raisonnement", "▏ Je lis le fichier", "aichat> Voici la réponse"]
        );
    }

    #[test]
    fn tags_split_across_chunks_are_recognised() {
        let recus = recevoir_tout(&["<thi", "nk>Pense\n</th", "ink>Ok\n"]);
        assert_eq!(
            lignes(&recus),
            vec!["🧠 Raisonnement", "▏ Pense", "aichat> Ok"]
        );
    }

    #[test]
    fn answer_code_blocks_are_framed() {
        let recus = recevoir_tout(&["Voici :\n```rust\nfn main() {}\n```\nFin\n"]);
        assert_eq!(
            lignes(&recus),
            vec!["aichat> Voici :", "┌ code rust", "│ fn main() {}", "└", "Fin"]
        );
    }

    #[test]
    fn answer_is_sent_before_the_line_ends() {
        let recus = recevoir_tout(&["Bonj", "our\n"]);
        assert!(recus
            .iter()
            .any(|evt| matches!(evt, Progres::Partiel(p) if p == "aichat> Bonj")));
        assert_eq!(lignes(&recus), vec!["aichat> Bonjour"]);
    }

    #[test]
    fn rattrapage_appels_texte_accepte_les_formats_locaux_et_filtre_les_outils() {
        let autorises: std::collections::HashSet<String> =
            ["fs_read", "fs_grep"].into_iter().map(str::to_string).collect();

        // 1. Balise <tool_call> (Qwen / Hermes)
        let qwen = "<think>je cherche</think>\n<tool_call>\n{\"name\": \"fs_read\", \"arguments\": {\"path\": \"Cargo.toml\"}}\n</tool_call>";
        let appels = rattraper_appels_texte(qwen, &autorises);
        assert_eq!(appels.len(), 1);
        assert_eq!(appels[0].name, "fs_read");
        assert_eq!(appels[0].arguments["path"], "Cargo.toml");

        // 2. JSON nu
        let nu = "{\"tool\": \"fs_grep\", \"arguments\": {\"motif\": \"main\"}}";
        let appels = rattraper_appels_texte(nu, &autorises);
        assert_eq!(appels.len(), 1);
        assert_eq!(appels[0].name, "fs_grep");

        // 3. Bloc ```json avec courte annonce
        let bloc = "Je lis le fichier :\n```json\n{\"name\": \"fs_read\", \"arguments\": {\"path\": \"a.rs\"}}\n```";
        assert_eq!(rattraper_appels_texte(bloc, &autorises).len(), 1);

        // 4. Outil non autorisé pour cet agent (ex: cmd_run chez analyst) -> ignoré !
        let interdit = "<tool_call>{\"name\": \"cmd_run\", \"arguments\": {\"commande\": \"ls\"}}</tool_call>";
        assert!(rattraper_appels_texte(interdit, &autorises).is_empty());

        // 5. Long exposé documentaire contenant un exemple ```json -> ignoré !
        let expose = format!(
            "{}\n```json\n{{\"name\": \"fs_read\", \"arguments\": {{\"path\": \"a.rs\"}}}}\n```",
            "Explication détaillée. ".repeat(20)
        );
        assert!(rattraper_appels_texte(&expose, &autorises).is_empty());
    }
}
