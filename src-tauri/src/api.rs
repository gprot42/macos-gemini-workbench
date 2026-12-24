use crate::{
    codegen, AttachedFile, ChatResponse, DeepResearchOptions, DeepResearchResponse, Message,
    ResearchAttachment, ResearchImage,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use reqwest::Client;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

const VERTEX_AI_ENDPOINT: &str = "https://aiplatform.googleapis.com";
const AI_STUDIO_ENDPOINT: &str = "https://generativelanguage.googleapis.com";
const OPENROUTER_ENDPOINT: &str = "https://openrouter.ai/api/v1";
const XAI_ENDPOINT: &str = "https://api.x.ai/v1";
const KILOCODE_ENDPOINT: &str = "https://api.kilocode.ai/v1";

/// HTTP client for provider calls. Without these limits a stalled connection hangs a
/// request forever; long thinking replies still fit well inside the overall limit.
fn http_client() -> Client {
    Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20))
        .timeout(std::time::Duration::from_secs(30 * 60))
        .build()
        .unwrap_or_else(|_| Client::new())
}

pub async fn send_chat_message(
    prompt: String,
    history: Vec<Message>,
    model_id: String,
    ai_studio_model_id: Option<String>,
    publisher: String,
    endpoint: String,
    api_key: String,
    project_id: String,
    use_1m_context: bool,
    use_memory: bool,
    use_grounding: bool,
    thinking_level: Option<String>,
    include_thoughts: bool,
    custom_url: Option<String>,
    custom_login: Option<String>,
    custom_password: Option<String>,
    attached_file: Option<AttachedFile>,
) -> Result<ChatResponse, String> {
    let client = http_client();

    let url = build_url(
        &endpoint,
        &publisher,
        &model_id,
        ai_studio_model_id.as_deref(),
        &project_id,
        custom_url.as_deref(),
    )?;

    // A custom endpoint is an OpenAI-compatible server: it gets that request format
    // and reply parsing regardless of which built-in model was selected before.
    let custom = endpoint == "custom";
    let publisher = if custom { "openrouter".to_string() } else { publisher };
    let thinking_level = if custom { None } else { thinking_level };
    if custom && model_id.trim().is_empty() {
        return Err("Enter the model name your custom endpoint expects.".to_string());
    }

    let payload = build_payload(
        &publisher,
        &prompt,
        &history,
        use_1m_context,
        use_memory,
        use_grounding,
        thinking_level.as_deref(),
        include_thoughts,
        attached_file.as_ref(),
        &endpoint,
        &model_id,
    )?;

    let mut request = client.post(&url).json(&payload);

    match endpoint.as_str() {
        "ai_studio" => {
            request = request.header("x-goog-api-key", &api_key);
        }
        "vertex_ai" => {
            // Vertex AI only accepts OAuth tokens; API keys are rejected with API_KEY_SERVICE_BLOCKED
            let token = if crate::auth::has_service_account_key() {
                crate::auth::get_access_token().await?
            } else {
                return Err("Vertex AI requires a service account (place your key at ~/.gemini-workbench/vertex-key.json). To use an AI Studio API key, switch the endpoint to AI Studio and pick a Gemini model.".to_string());
            };
            request = request.header("Authorization", format!("Bearer {}", token));
        }
        "openrouter" => {
            request = request
                .header("Authorization", format!("Bearer {}", api_key))
                .header("HTTP-Referer", "https://gemini-workbench.app")
                .header("X-Title", "Gemini Workbench");
        }
        "xai" | "kilocode" => {
            request = request.header("Authorization", format!("Bearer {}", api_key));
        }
        "custom" => {
            // Custom endpoint authentication: support both Basic auth (login:password) and Bearer token
            if let (Some(login), Some(password)) = (&custom_login, &custom_password) {
                if !login.is_empty() && !password.is_empty() {
                    // Use Basic authentication
                    use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
                    let credentials = BASE64.encode(format!("{}:{}", login, password));
                    request = request.header("Authorization", format!("Basic {}", credentials));
                } else if !password.is_empty() {
                    // Use Bearer token if only password is provided
                    request = request.header("Authorization", format!("Bearer {}", password));
                }
            } else if let Some(ref password) = custom_password {
                if !password.is_empty() {
                    request = request.header("Authorization", format!("Bearer {}", password));
                }
            }
        }
        _ => {}
    }

    if publisher == "anthropic" {
        let mut beta_headers = Vec::new();
        // Only fixed-budget models need the interleaved thinking beta; adaptive thinking enables it itself
        if let Some(ref level) = thinking_level {
            if level != "none" && !level.is_empty() && claude_uses_thinking_budget(&model_id) {
                beta_headers.push("interleaved-thinking-2025-05-14");
            }
        }
        if use_memory {
            beta_headers.push("context-management-2025-06-27");
        }
        if !beta_headers.is_empty() {
            request = request.header("anthropic-beta", beta_headers.join(","));
        }
    }

    let response = request
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("API error {}: {}", status, body));
    }

    let body = response
        .text()
        .await
        .map_err(|e| format!("Failed to read response: {}", e))?;

    parse_response(&body, &publisher, include_thoughts, &prompt)
}

pub async fn generate_image(
    prompt: String,
    api_key: String,
    edit_image: Option<String>,
    edit_image_mime_type: Option<String>,
    model_id: Option<String>,
    search_mode: Option<String>,
    image_size: Option<String>,
) -> Result<String, String> {
    let client = http_client();
    let model = model_id.unwrap_or_else(|| "gemini-3-pro-image".to_string());
    let url = format!(
        "{}/v1beta/models/{}:generateContent",
        AI_STUDIO_ENDPOINT, model
    );

    let mut parts = vec![json!({"text": prompt})];

    if let Some(image_data) = edit_image {
        let mime_type = edit_image_mime_type.unwrap_or_else(|| "image/png".to_string());
        parts.push(json!({
            "inline_data": {
                "mime_type": mime_type,
                "data": image_data
            }
        }));
    }

    let mut payload = json!({
        "contents": [{
            "parts": parts
        }],
        "generationConfig": {
            "responseModalities": ["TEXT", "IMAGE"]
        }
    });

    if let Some(size) = image_size {
        payload["generationConfig"]["imageConfig"] = json!({ "imageSize": size });
    }

    match search_mode.as_deref() {
        Some("web") => {
            payload["tools"] = json!([{
                "google_search": {
                    "search_types": ["web_search"]
                }
            }]);
        }
        Some("web_images") => {
            payload["tools"] = json!([{
                "google_search": {
                    "search_types": ["web_search", "image_search"]
                }
            }]);
        }
        Some("reference") => {
            payload["tools"] = json!([{
                "google_search": {
                    "search_types": ["web_search", "image_search"]
                }
            }]);
        }
        _ => {}
    }

    let response = client
        .post(&url)
        .header("x-goog-api-key", &api_key)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("API error {}: {}", status, body));
    }

    let body: Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse response: {}", e))?;

    if let Some(candidates) = body.get("candidates").and_then(|c| c.as_array()) {
        if let Some(first) = candidates.first() {
            if let Some(parts) = first
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    if let Some(inline_data) = part.get("inlineData") {
                        if let Some(data) = inline_data.get("data").and_then(|d| d.as_str()) {
                            return Ok(data.to_string());
                        }
                    }
                }
            }
        }
    }

    Err("No image data in response".to_string())
}

const INTERACTIONS_API_REVISION: &str = "2026-05-20";

fn build_research_input(prompt: &str, attachments: Option<&Vec<ResearchAttachment>>) -> Value {
    let Some(attachments) = attachments.filter(|a| !a.is_empty()) else {
        return json!(prompt);
    };

    let mut parts = vec![json!({ "type": "text", "text": prompt })];
    for att in attachments {
        if att.mime_type.starts_with("image/") {
            parts.push(json!({
                "type": "image",
                "mime_type": att.mime_type,
                "data": att.data
            }));
        } else {
            parts.push(json!({
                "type": "document",
                "mime_type": att.mime_type,
                "data": att.data
            }));
        }
    }
    json!(parts)
}

fn build_research_agent_config(options: &DeepResearchOptions) -> Option<Value> {
    let planning = options.collaborative_planning;
    let visualization = options.visualization.unwrap_or(false);

    if planning.is_none() && !visualization {
        return None;
    }

    let mut config = json!({ "type": "deep-research" });

    if let Some(plan) = planning {
        config["collaborative_planning"] = json!(plan);
        config["thinking_summaries"] = json!("auto");
    }

    if visualization {
        config["visualization"] = json!("auto");
    }

    Some(config)
}

fn build_research_tools(options: &DeepResearchOptions) -> Option<Value> {
    let mut tools: Vec<Value> = Vec::new();

    if let Some(stores) = &options.file_search_store_names {
        if !stores.is_empty() {
            tools.push(json!({
                "type": "file_search",
                "file_search_store_names": stores
            }));
        }
    }

    if let Some(mcp_servers) = &options.mcp_servers {
        for mcp in mcp_servers {
            if mcp.url.is_empty() {
                continue;
            }
            let mut tool = json!({
                "type": "mcp_server",
                "name": mcp.name,
                "url": mcp.url
            });
            if let Some(token) = &mcp.auth_token {
                if !token.is_empty() {
                    tool["headers"] = json!({ "Authorization": format!("Bearer {}", token) });
                }
            }
            tools.push(tool);
        }
    }

    if tools.is_empty() {
        None
    } else {
        Some(json!(tools))
    }
}

/// Extract text and images from an Interactions API response.
fn extract_interaction_content(body: &Value) -> (String, Vec<ResearchImage>) {
    let mut text_parts: Vec<String> = Vec::new();
    let mut images: Vec<ResearchImage> = Vec::new();

    if let Some(steps) = body.get("steps").and_then(|s| s.as_array()) {
        for step in steps {
            if step.get("type").and_then(|t| t.as_str()) != Some("model_output") {
                continue;
            }
            let Some(content) = step.get("content").and_then(|c| c.as_array()) else {
                continue;
            };
            for part in content {
                match part.get("type").and_then(|t| t.as_str()) {
                    Some("text") => {
                        if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                            if !text.is_empty() {
                                text_parts.push(text.to_string());
                            }
                        }
                    }
                    Some("image") => {
                        if let Some(data) = part.get("data").and_then(|d| d.as_str()) {
                            let mime_type = part
                                .get("mime_type")
                                .or_else(|| part.get("mimeType"))
                                .and_then(|m| m.as_str())
                                .unwrap_or("image/png");
                            images.push(ResearchImage {
                                mime_type: mime_type.to_string(),
                                data: data.to_string(),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let text = if text_parts.is_empty() {
        extract_interaction_text(body).unwrap_or_default()
    } else {
        text_parts.join("\n\n")
    };

    (text, images)
}

/// Extract final text from an Interactions API response (steps schema with legacy fallback).
fn extract_interaction_text(body: &Value) -> Option<String> {
    if let Some(steps) = body.get("steps").and_then(|s| s.as_array()) {
        for step in steps.iter().rev() {
            let step_type = step.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if step_type == "model_output" {
                if let Some(content) = step.get("content").and_then(|c| c.as_array()) {
                    let text: String = content
                        .iter()
                        .filter_map(|part| {
                            if part.get("type").and_then(|t| t.as_str()) == Some("text") {
                                part.get("text").and_then(|t| t.as_str())
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            } else if step_type == "text" {
                if let Some(text) = step.get("text").and_then(|t| t.as_str()) {
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
            }
        }
    }

    if let Some(outputs) = body.get("outputs").and_then(|o| o.as_array()) {
        for output in outputs.iter().rev() {
            if let Some(text) = output.get("text").and_then(|t| t.as_str()) {
                if !text.is_empty() {
                    return Some(text.to_string());
                }
            }
        }
    }

    None
}

/// Deep Research using the Interactions API
/// This uses the background execution pattern with polling
pub async fn deep_research(options: DeepResearchOptions) -> Result<DeepResearchResponse, String> {
    let client = http_client();
    let agent_id = options
        .agent
        .as_deref()
        .unwrap_or("deep-research-preview-04-2026")
        .to_string();
    let timeout_minutes = options.timeout_minutes.unwrap_or(60);
    let is_planning = options.collaborative_planning.unwrap_or(false);

    // Step 1: Start the research task in background
    let create_url = format!("{}/v1beta/interactions", AI_STUDIO_ENDPOINT);

    let input = build_research_input(&options.prompt, options.attachments.as_ref());

    let mut create_payload = json!({
        "input": input,
        "agent": agent_id,
        "background": true
    });

    if let Some(prev_id) = &options.previous_interaction_id {
        create_payload["previous_interaction_id"] = json!(prev_id);
    }

    if let Some(agent_config) = build_research_agent_config(&options) {
        create_payload["agent_config"] = agent_config;
    }

    if let Some(tools) = build_research_tools(&options) {
        create_payload["tools"] = tools;
    }
    
    let create_response = client
        .post(&create_url)
        .header("x-goog-api-key", &options.api_key)
        .header("Content-Type", "application/json")
        .header("Api-Revision", INTERACTIONS_API_REVISION)
        .json(&create_payload)
        .send()
        .await
        .map_err(|e| format!("Failed to start research: {}", e))?;
    
    if !create_response.status().is_success() {
        let status = create_response.status();
        let body = create_response.text().await.unwrap_or_default();
        return Err(format!("Failed to start research {}: {}", status, body));
    }
    
    let create_body: Value = create_response
        .json()
        .await
        .map_err(|e| format!("Failed to parse create response: {}", e))?;
    
    let interaction_id = create_body
        .get("id")
        .and_then(|id| id.as_str())
        .ok_or_else(|| "No interaction ID in response".to_string())?;
    
    // Step 2: Poll for completion
    let poll_url = format!("{}/v1beta/interactions/{}", AI_STUDIO_ENDPOINT, interaction_id);
    let max_attempts = (timeout_minutes * 6) as usize; // 10s intervals = 6 per minute
    
    // Research runs for up to an hour on Google's side; one dropped poll or a 5xx
    // must not throw the run away. Give up only after several failures in a row.
    const MAX_POLL_FAILURES: u32 = 6;
    let mut poll_failures = 0u32;

    for attempt in 0..max_attempts {
        tokio::time::sleep(tokio::time::Duration::from_secs(10)).await;

        let polled: Result<Value, String> = async {
            let response = client
                .get(&poll_url)
                .header("x-goog-api-key", &options.api_key)
                .header("Api-Revision", INTERACTIONS_API_REVISION)
                .timeout(std::time::Duration::from_secs(60))
                .send()
                .await
                .map_err(|e| format!("Poll request failed: {}", e.without_url()))?;
            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                let message = format!("Poll failed {}: {}", status, body);
                // Client errors (bad key, unknown interaction) will not fix themselves.
                return Err(if status.is_client_error() && status.as_u16() != 429 {
                    format!("fatal:{}", message)
                } else {
                    message
                });
            }
            response
                .json()
                .await
                .map_err(|e| format!("Failed to parse poll response: {}", e))
        }
        .await;

        let poll_body = match polled {
            Ok(body) => {
                poll_failures = 0;
                body
            }
            Err(e) => {
                poll_failures += 1;
                if let Some(fatal) = e.strip_prefix("fatal:") {
                    return Err(format!("{} (interaction {})", fatal, interaction_id));
                }
                if poll_failures >= MAX_POLL_FAILURES {
                    return Err(format!("{} (interaction {}, after {} failed checks)", e, interaction_id, poll_failures));
                }
                eprintln!("Research poll failed (attempt {}, {} in a row): {}", attempt, poll_failures, e);
                continue;
            }
        };
        
        let status = poll_body
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("unknown");
        
        match status {
            "completed" => {
                let (text, images) = extract_interaction_content(&poll_body);
                if text.is_empty() && images.is_empty() {
                    return Err("No output in completed research".to_string());
                }
                return Ok(DeepResearchResponse {
                    content: text,
                    images,
                    interaction_id: interaction_id.to_string(),
                    is_plan: is_planning,
                    raw_json: serde_json::to_string(&poll_body).unwrap_or_default(),
                });
            }
            "failed" => {
                let error = api_error_message(&poll_body).unwrap_or_else(|| "Unknown error".to_string());
                return Err(format!("Research failed: {}", error));
            }
            "cancelled" | "canceled" | "incomplete" | "expired" => {
                let detail = api_error_message(&poll_body).map(|e| format!(": {}", e)).unwrap_or_default();
                return Err(format!("Research ended without a result (status: {}){}", status, detail));
            }
            "running" | "pending" | "in_progress" | "requires_action" => {
                continue;
            }
            _ => {
                // Unknown status, log and continue
                eprintln!("Unknown research status: {} (attempt {})", status, attempt);
            }
        }
    }
    
    Err(format!("Research timed out after {} minutes", timeout_minutes))
}

pub async fn layout_parse(
    file_data: String,
    mime_type: String,
    mode: String,
    api_key: String,
    system_prompt: String,
) -> Result<String, String> {
    let client = http_client();

    let model = "gemini-3.5-flash";
    let url = format!(
        "{}/v1beta/models/{}:generateContent",
        AI_STUDIO_ENDPOINT, model
    );

    let payload = json!({
        "systemInstruction": {
            "parts": [{"text": system_prompt}]
        },
        "contents": [{
            "parts": [
                {
                    "inline_data": {
                        "mime_type": mime_type,
                        "data": file_data
                    }
                },
                {
                    "text": match mode.as_str() {
                        "ocr" => "Parse this document completely. Extract all text, layout elements, headings, tables, figures, headers, and footers with full structural awareness.",
                        "rag" => "Create context-aware chunks from this document optimized for search and RAG retrieval. Each chunk must include ancestral headings and be self-contained.",
                        "structured" => "Extract all structured data from this document into a clean JSON format. Include tables, key-value pairs, figures, sections, and any financial or form data.",
                        _ => "Parse this document and extract its content."
                    }
                }
            ]
        }],
        "generationConfig": {
            "maxOutputTokens": 65536
        }
    });

    let response = client
        .post(&url)
        .header("x-goog-api-key", &api_key)
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("API error {}: {}", status, body));
    }

    let body: Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse response: {}", e))?;

    if let Some(candidates) = body.get("candidates").and_then(|c| c.as_array()) {
        if let Some(first) = candidates.first() {
            if let Some(parts) = first
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
            {
                let mut result = String::new();
                for part in parts {
                    if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                        result.push_str(text);
                    }
                }
                if !result.is_empty() {
                    return Ok(result);
                }
            }
        }
    }

    Err("No content in response".to_string())
}

// --- File Search RAG ---

pub async fn rag_create_store(api_key: String, display_name: String) -> Result<Value, String> {
    let client = http_client();
    let url = format!("{}/v1beta/fileSearchStores?key={}", AI_STUDIO_ENDPOINT, api_key);
    let resp = client
        .post(&url)
        .json(&json!({ "displayName": display_name }))
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("API error: {}", body));
    }
    resp.json::<Value>().await.map_err(|e| format!("Parse error: {}", e))
}

pub async fn rag_list_stores(api_key: String) -> Result<Value, String> {
    let client = http_client();
    let url = format!("{}/v1beta/fileSearchStores?key={}", AI_STUDIO_ENDPOINT, api_key);
    let resp = client.get(&url).send().await.map_err(|e| format!("Request failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("API error: {}", body));
    }
    resp.json::<Value>().await.map_err(|e| format!("Parse error: {}", e))
}

pub async fn rag_delete_store(api_key: String, store_name: String) -> Result<Value, String> {
    let client = http_client();
    let url = format!("{}/v1beta/{}?key={}&force=true", AI_STUDIO_ENDPOINT, store_name, api_key);
    let resp = client.delete(&url).send().await.map_err(|e| format!("Request failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("API error: {}", body));
    }
    resp.json::<Value>().await.map_err(|e| format!("Parse error: {}", e))
}

pub async fn rag_upload_file(api_key: String, store_name: String, file_data: String, mime_type: String, display_name: String) -> Result<Value, String> {
    let client = http_client();

    let upload_url = format!("{}/upload/v1beta/files?key={}", AI_STUDIO_ENDPOINT, api_key);
    let decoded = BASE64.decode(&file_data).map_err(|e| format!("Base64 decode error: {}", e))?;
    let resp = client
        .post(&upload_url)
        .header("X-Goog-Upload-Protocol", "raw")
        .header("Content-Type", &mime_type)
        .header("X-Goog-Upload-Header-Content-Type", &mime_type)
        .body(decoded)
        .send()
        .await
        .map_err(|e| format!("Upload failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Upload error: {}", body));
    }
    let upload_result: Value = resp.json().await.map_err(|e| format!("Parse error: {}", e))?;
    let file_name = upload_result["file"]["name"].as_str().ok_or("Missing file name in upload response")?;

    let import_url = format!("{}/v1beta/{}:importFile?key={}", AI_STUDIO_ENDPOINT, store_name, api_key);
    let import_resp = client
        .post(&import_url)
        .json(&json!({ "fileName": file_name, "displayName": display_name }))
        .send()
        .await
        .map_err(|e| format!("Import failed: {}", e))?;
    if !import_resp.status().is_success() {
        let body = import_resp.text().await.unwrap_or_default();
        return Err(format!("Import error: {}", body));
    }
    import_resp.json::<Value>().await.map_err(|e| format!("Parse error: {}", e))
}

pub async fn rag_list_files(api_key: String, store_name: String) -> Result<Value, String> {
    let client = http_client();
    let url = format!("{}/v1beta/{}/files?key={}", AI_STUDIO_ENDPOINT, store_name, api_key);
    let resp = client.get(&url).send().await.map_err(|e| format!("Request failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("API error: {}", body));
    }
    resp.json::<Value>().await.map_err(|e| format!("Parse error: {}", e))
}

pub async fn rag_delete_file(api_key: String, file_name: String) -> Result<Value, String> {
    let client = http_client();
    let url = format!("{}/v1beta/{}?key={}", AI_STUDIO_ENDPOINT, file_name, api_key);
    let resp = client.delete(&url).send().await.map_err(|e| format!("Request failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("API error: {}", body));
    }
    Ok(json!({"deleted": true}))
}

pub async fn rag_query(api_key: String, store_names: Vec<String>, query: String, model: String) -> Result<Value, String> {
    let client = http_client();
    let model_id = if model.is_empty() { "gemini-3.5-flash" } else { &model };
    let url = format!("{}/v1beta/models/{}:generateContent?key={}", AI_STUDIO_ENDPOINT, model_id, api_key);

    let payload = json!({
        "contents": [{ "parts": [{ "text": query }] }],
        "tools": [{
            "fileSearch": {
                "fileSearchStoreNames": store_names
            }
        }],
        "generationConfig": { "maxOutputTokens": 65536 }
    });

    let resp = client
        .post(&url)
        .json(&payload)
        .timeout(std::time::Duration::from_secs(300))
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("API error: {}", body));
    }
    let body: Value = resp.json().await.map_err(|e| format!("Parse error: {}", e))?;

    let text: String = body["candidates"][0]["content"]["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter(|p| !p.get("thought").and_then(|t| t.as_bool()).unwrap_or(false))
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect()
        })
        .unwrap_or_default();
    if text.trim().is_empty() {
        let reason = body["promptFeedback"]["blockReason"]
            .as_str()
            .or_else(|| body["candidates"][0]["finishReason"].as_str())
            .unwrap_or("no text returned");
        return Err(format!("The knowledge base query returned no answer ({}).", reason));
    }

    let grounding = body["candidates"][0]
        .get("groundingMetadata")
        .cloned()
        .unwrap_or(json!(null));

    Ok(json!({ "text": text, "groundingMetadata": grounding }))
}

pub async fn rag_embed_content(api_key: String, text: String, task_type: Option<String>) -> Result<Value, String> {
    let client = http_client();
    let url = format!("{}/v1beta/models/gemini-embedding-2:embedContent?key={}", AI_STUDIO_ENDPOINT, api_key);
    let mut payload = json!({
        "content": { "parts": [{ "text": text }] }
    });
    if let Some(tt) = task_type {
        payload["taskType"] = json!(tt);
    }
    let resp = client
        .post(&url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("API error: {}", body));
    }
    let body: Value = resp.json().await.map_err(|e| format!("Parse error: {}", e))?;
    let values = body["embedding"]["values"].clone();
    Ok(json!({ "values": values, "dimensions": values.as_array().map(|a| a.len()).unwrap_or(0) }))
}

pub async fn rag_embed_batch(api_key: String, texts: Vec<String>, task_type: Option<String>) -> Result<Value, String> {
    let client = http_client();
    let url = format!("{}/v1beta/models/gemini-embedding-2:batchEmbedContents?key={}", AI_STUDIO_ENDPOINT, api_key);
    let requests: Vec<Value> = texts.iter().map(|t| {
        let mut req = json!({
            "model": "models/gemini-embedding-2",
            "content": { "parts": [{ "text": t }] }
        });
        if let Some(ref tt) = task_type {
            req["taskType"] = json!(tt);
        }
        req
    }).collect();
    let resp = client
        .post(&url)
        .json(&json!({ "requests": requests }))
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("API error: {}", body));
    }
    let body: Value = resp.json().await.map_err(|e| format!("Parse error: {}", e))?;
    let embeddings = body["embeddings"].as_array()
        .map(|arr| arr.iter().map(|e| e["values"].clone()).collect::<Vec<_>>())
        .unwrap_or_default();
    Ok(json!({ "embeddings": embeddings, "count": embeddings.len() }))
}

fn json_str<'a>(value: &'a Value, snake: &str, camel: &str) -> Option<&'a str> {
    value
        .get(snake)
        .or_else(|| value.get(camel))
        .and_then(|v| v.as_str())
}

fn collect_word_annotations(body: &Value) -> Vec<Value> {
    let mut words = Vec::new();
    let Some(steps) = body.get("steps").and_then(|s| s.as_array()) else {
        return words;
    };
    for step in steps {
        let Some(content) = step.get("content").and_then(|c| c.as_array()) else {
            continue;
        };
        for part in content {
            let Some(annotations) = part.get("annotations").and_then(|a| a.as_array()) else {
                continue;
            };
            for annotation in annotations {
                let ann_type = json_str(annotation, "type", "type").unwrap_or("");
                if ann_type == "word_info" || ann_type == "wordInfo" {
                    words.push(annotation.clone());
                }
            }
        }
    }
    words
}

fn format_word_annotations(words: &[Value]) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut current_speaker = String::new();
    let mut current_start = String::new();
    let mut current_end = String::new();
    let mut current_words: Vec<String> = Vec::new();

    let flush = |speaker: &str,
                 start: &str,
                 end: &str,
                 tokens: &[String],
                 out: &mut Vec<String>| {
        if tokens.is_empty() {
            return;
        }
        let text = tokens.join(" ");
        let mut prefix = String::new();
        if !speaker.is_empty() {
            prefix.push_str(&format!("[{}] ", speaker));
        }
        if !start.is_empty() && !end.is_empty() {
            prefix.push_str(&format!("{}–{}  ", start, end));
        } else if !start.is_empty() {
            prefix.push_str(&format!("{}  ", start));
        }
        out.push(format!("{}{}", prefix, text));
    };

    for word in words {
        let speaker = json_str(word, "speaker", "speaker").unwrap_or("").to_string();
        let start = json_str(word, "start_offset", "startOffset")
            .unwrap_or("")
            .to_string();
        let end = json_str(word, "end_offset", "endOffset")
            .unwrap_or("")
            .to_string();
        let text = json_str(word, "text", "text").unwrap_or("").to_string();
        if text.is_empty() {
            continue;
        }

        if !current_words.is_empty() && speaker != current_speaker {
            flush(
                &current_speaker,
                &current_start,
                &current_end,
                &current_words,
                &mut lines,
            );
            current_words.clear();
            current_start = start.clone();
        }

        if current_words.is_empty() {
            current_speaker = speaker;
            current_start = start;
        }
        current_end = end;
        current_words.push(text);
    }

    flush(
        &current_speaker,
        &current_start,
        &current_end,
        &current_words,
        &mut lines,
    );
    lines.join("\n")
}

fn extract_transcript(body: &Value) -> Option<String> {
    let words = collect_word_annotations(body);
    if !words.is_empty() {
        let formatted = format_word_annotations(&words);
        if !formatted.is_empty() {
            return Some(formatted);
        }
    }

    if let Some(text) = json_str(body, "output_text", "outputText") {
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }

    extract_interaction_text(body)
}

pub async fn speech_to_text(
    audio_data: String,
    mime_type: String,
    language_code: String,
    api_key: String,
    _project_id: String,
    mode: Option<String>,
    diarization: Option<bool>,
    timestamps: Option<bool>,
    custom_vocabulary: Option<Vec<String>>,
) -> Result<String, String> {
    let client = http_client();
    let url = format!("{}/v1beta/interactions", AI_STUDIO_ENDPOINT);

    let mode_name = mode
        .as_deref()
        .map(|m| m.to_ascii_lowercase())
        .unwrap_or_else(|| "smart".to_string());
    let smart = mode_name == "smart";
    let use_diarization = diarization.unwrap_or(false) && !smart;
    let use_timestamps = timestamps.unwrap_or(false) && !smart;

    let mut transcription_config = serde_json::Map::new();

    if language_code.is_empty() || language_code == "auto" {
        transcription_config.insert("language_codes".to_string(), json!([]));
    } else {
        transcription_config.insert("language_codes".to_string(), json!([language_code]));
    }

    if let Some(vocab) = custom_vocabulary {
        let terms: Vec<String> = vocab
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .take(1000)
            .collect();
        if !terms.is_empty() {
            transcription_config.insert("custom_vocabulary".to_string(), json!(terms));
        }
    }

    if smart {
        transcription_config.insert("mode".to_string(), json!({ "type": "smart" }));
    } else {
        let mut verbatim = json!({ "type": "verbatim" });
        if use_diarization {
            verbatim["diarization_mode"] = json!("speaker");
        }
        if use_timestamps {
            verbatim["timestamp_granularities"] = json!(["word"]);
        }
        transcription_config.insert("mode".to_string(), verbatim);
    }

    let payload = json!({
        "model": "gemini-transcribe-1",
        "input": [{
            "type": "audio",
            "data": audio_data,
            "mime_type": mime_type
        }],
        "generation_config": {
            "transcription_config": transcription_config
        }
    });

    let response = client
        .post(&url)
        .header("x-goog-api-key", &api_key)
        .header("Content-Type", "application/json")
        .header("Api-Revision", INTERACTIONS_API_REVISION)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("API error {}: {}", status, body));
    }

    let body: Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse response: {}", e))?;

    if let Some(status) = json_str(&body, "status", "status") {
        if status == "failed" {
            let error = json_str(&body, "error", "error")
                .map(|s| s.to_string())
                .or_else(|| body.get("error").map(|e| e.to_string()))
                .unwrap_or_else(|| "Unknown error".to_string());
            return Err(format!("Transcription failed: {}", error));
        }
    }

    extract_transcript(&body).filter(|t| !t.trim().is_empty()).ok_or_else(|| {
        "No transcript in response. The audio may be too short, silent, or in an unsupported format."
            .to_string()
    })
}

fn build_url(
    endpoint: &str,
    publisher: &str,
    model_id: &str,
    ai_studio_model_id: Option<&str>,
    project_id: &str,
    custom_url: Option<&str>,
) -> Result<String, String> {
    match endpoint {
        "custom" => {
            custom_url
                .map(|u| u.to_string())
                .ok_or_else(|| "Custom URL required".to_string())
        }
        "ai_studio" => {
            let model = ai_studio_model_id.unwrap_or(model_id.split(':').next().unwrap_or(model_id));
            Ok(format!(
                "{}/v1beta/models/{}:streamGenerateContent",
                AI_STUDIO_ENDPOINT, model
            ))
        }
        "vertex_ai" => {
            let parts: Vec<&str> = model_id.split(':').collect();
            let model_path = parts.first().unwrap_or(&model_id);
            let method = parts.get(1).unwrap_or(&"predict");
            Ok(format!(
                "{}/v1/projects/{}/locations/global/publishers/{}/models/{}:{}",
                VERTEX_AI_ENDPOINT, project_id, publisher, model_path, method
            ))
        }
        "openrouter" => {
            Ok(format!("{}/chat/completions", OPENROUTER_ENDPOINT))
        }
        "xai" => {
            Ok(format!("{}/chat/completions", XAI_ENDPOINT))
        }
        "kilocode" => {
            Ok(format!("{}/chat/completions", KILOCODE_ENDPOINT))
        }
        _ => Err(format!("Unknown endpoint: {}", endpoint)),
    }
}

fn build_payload(
    publisher: &str,
    prompt: &str,
    history: &[Message],
    use_1m_context: bool,
    use_memory: bool,
    use_grounding: bool,
    thinking_level: Option<&str>,
    include_thoughts: bool,
    attached_file: Option<&AttachedFile>,
    endpoint: &str,
    model_id: &str,
) -> Result<Value, String> {
    match publisher {
        "anthropic" => build_anthropic_payload(
            prompt,
            history,
            use_1m_context,
            use_memory,
            thinking_level,
            attached_file,
            model_id,
        ),
        "google" => build_google_payload(
            prompt,
            history,
            use_grounding,
            thinking_level,
            include_thoughts,
            attached_file,
            endpoint,
            model_id,
        ),
        "openrouter" | "xai" | "kilocode" => build_openai_payload(
            prompt,
            history,
            attached_file,
            model_id,
            thinking_level,
        ),
        _ => Err(format!("Unknown publisher: {}", publisher)),
    }
}

/// Claude models up to Haiku 4.5 take a fixed thinking budget. Later models reject
/// `budget_tokens` and use adaptive thinking steered by `output_config.effort`.
fn claude_uses_thinking_budget(model_id: &str) -> bool {
    model_id.contains("claude-haiku-4-5")
}

/// Models where thinking cannot be switched off; effort is the only control.
fn claude_thinking_always_on(model_id: &str) -> bool {
    ["claude-opus-5-5", "claude-sonnet-5-5", "claude-fable-5", "claude-mythos-5"]
        .iter()
        .any(|m| model_id.contains(m))
}

fn claude_effort(level: &str, model_id: &str) -> &'static str {
    match level {
        "minimal" | "low" => "low",
        "medium" => "medium",
        // xhigh arrived with Opus 4.7; the 4.6 models stop at high
        "xhigh" if !model_id.contains("-4-6") => "xhigh",
        _ => "high",
    }
}

/// A non-image attachment as prompt text. Anything that is not UTF-8 text is an
/// error: dropping it silently makes the model answer as if nothing was attached.
fn attachment_as_text(file: &AttachedFile, supported: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
    let text = BASE64
        .decode(&file.data)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| {
            format!(
                "Can't attach {} ({}): {}.",
                file.path,
                if file.mime_type.is_empty() { "unknown type" } else { file.mime_type.as_str() },
                supported
            )
        })?;
    Ok(format!("[File: {}]\n{}\n[End of file]", file.path, text))
}

/// The message inside a provider's `{"error": ...}` body, which can arrive with HTTP 200.
fn api_error_message(data: &Value) -> Option<String> {
    let error = data.get("error")?;
    if error.is_null() {
        return None;
    }
    Some(
        error
            .get("message")
            .and_then(|m| m.as_str())
            .or_else(|| error.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| error.to_string()),
    )
}

fn build_anthropic_payload(
    prompt: &str,
    history: &[Message],
    _use_1m_context: bool,
    use_memory: bool,
    thinking_level: Option<&str>,
    attached_file: Option<&AttachedFile>,
    model_id: &str,
) -> Result<Value, String> {
    let mut messages: Vec<Value> = history
        .iter()
        .map(|m| {
            json!({
                "role": m.role,
                "content": m.content
            })
        })
        .collect();

    let mut content = Vec::new();

    if let Some(file) = attached_file {
        if file.mime_type.starts_with("image/") {
            content.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": file.mime_type,
                    "data": file.data
                }
            }));
        } else if file.mime_type == "application/pdf" {
            content.push(json!({
                "type": "document",
                "source": {
                    "type": "base64",
                    "media_type": file.mime_type,
                    "data": file.data
                }
            }));
        } else {
            content.push(json!({
                "type": "text",
                "text": attachment_as_text(file, "Claude accepts images, PDFs and text files")?
            }));
        }
    }

    content.push(json!({
        "type": "text",
        "text": prompt
    }));

    messages.push(json!({
        "role": "user",
        "content": content
    }));

    let mut payload = json!({
        "anthropic_version": "vertex-2023-10-16",
        "messages": messages,
        "stream": true
    });

    payload["max_tokens"] = json!(64000);

    let level = thinking_level.filter(|l| *l != "none" && !l.is_empty());
    match level {
        Some(level) if claude_uses_thinking_budget(model_id) => {
            let budget_tokens = match level {
                "low" => 4096,
                "medium" => 16384,
                // Must stay below max_tokens (64000, the model's output limit).
                "high" => 32000,
                _ => 16384,
            };
            payload["thinking"] = json!({
                "type": "enabled",
                "budget_tokens": budget_tokens
            });
        }
        Some(level) => {
            payload["thinking"] = json!({ "type": "adaptive" });
            payload["output_config"] = json!({ "effort": claude_effort(level, model_id) });
        }
        // "None" on a model that always thinks: the lowest effort is the closest setting
        None if claude_thinking_always_on(model_id) => {
            payload["output_config"] = json!({ "effort": "low" });
        }
        None => {}
    }

    if use_memory {
        payload["tools"] = json!([{
            "type": "memory_20250818",
            "name": "memory"
        }]);
    }

    Ok(payload)
}

fn build_google_payload(
    prompt: &str,
    history: &[Message],
    use_grounding: bool,
    thinking_level: Option<&str>,
    include_thoughts: bool,
    attached_file: Option<&AttachedFile>,
    endpoint: &str,
    model_id: &str,
) -> Result<Value, String> {
    let mut contents: Vec<Value> = history
        .iter()
        .map(|m| {
            let role = if m.role == "assistant" { "model" } else { "user" };
            json!({
                "role": role,
                "parts": [{"text": m.content}]
            })
        })
        .collect();

    let mut parts = Vec::new();

    if let Some(file) = attached_file {
        if file.mime_type.starts_with("image/") {
            parts.push(json!({
                "inline_data": {
                    "mime_type": file.mime_type,
                    "data": file.data
                }
            }));
        } else if file.mime_type == "application/pdf"
            || file.mime_type.starts_with("audio/")
            || file.mime_type.starts_with("video/")
        {
            // Gemini reads these natively as inline data.
            parts.push(json!({
                "inline_data": {
                    "mime_type": file.mime_type,
                    "data": file.data
                }
            }));
        } else {
            parts.push(json!({
                "text": attachment_as_text(file, "Gemini accepts images, PDFs, audio, video and text files")?
            }));
        }
    }

    parts.push(json!({"text": prompt}));

    contents.push(json!({
        "role": "user",
        "parts": parts
    }));

    let mut generation_config = json!({
        "maxOutputTokens": 65536
    });

    // Only add thinking config for models that support it
    let supports_thinking = model_id.contains("thinking") || 
                            model_id.contains("gemini-3") || 
                            model_id.contains("gemini-4") || 
                            model_id.contains("gemini-helium") || 
                            model_id.contains("gemini-2.0-flash-thinking");
    
    if let Some(level) = thinking_level {
        if supports_thinking && level != "none" {
            generation_config["thinkingConfig"] = json!({
                "includeThoughts": include_thoughts,
                "thinkingLevel": level
            });
        }
    }

    let mut payload = json!({
        "contents": contents,
        "generationConfig": generation_config
    });

    if use_grounding {
        let grounding_tool = if endpoint == "ai_studio" {
            json!({"googleSearch": {}})
        } else {
            json!({"google_search": {}})
        };
        payload["tools"] = json!([grounding_tool]);
    }

    Ok(payload)
}

fn build_openai_payload(
    prompt: &str,
    history: &[Message],
    attached_file: Option<&AttachedFile>,
    model_id: &str,
    thinking_level: Option<&str>,
) -> Result<Value, String> {
    let mut messages: Vec<Value> = history
        .iter()
        .map(|m| {
            json!({
                "role": m.role,
                "content": m.content
            })
        })
        .collect();

    let mut content_parts: Vec<Value> = Vec::new();

    if let Some(file) = attached_file {
        if file.mime_type.starts_with("image/") {
            content_parts.push(json!({
                "type": "image_url",
                "image_url": {
                    "url": format!("data:{};base64,{}", file.mime_type, file.data)
                }
            }));
        } else {
            content_parts.push(json!({
                "type": "text",
                "text": attachment_as_text(file, "this provider accepts images and text files; use a Gemini or Claude model for PDFs")?
            }));
        }
    }

    content_parts.push(json!({
        "type": "text",
        "text": prompt
    }));

    let user_content = if content_parts.len() == 1 {
        json!(prompt)
    } else {
        json!(content_parts)
    };

    messages.push(json!({
        "role": "user",
        "content": user_content
    }));

    let mut payload = json!({
        "model": model_id,
        "messages": messages,
        "stream": false
    });

    if let Some(level) = thinking_level {
        if level != "none" {
            let effort = match level {
                "minimal" => "low",
                "low" | "medium" | "high" | "xhigh" => level,
                _ => "high",
            };
            let budget = match effort {
                "low" => 1024,
                "medium" => 4096,
                "high" => 16384,
                "xhigh" => 32768,
                _ => 4096,
            };
            // Gemini rejects explicit thinking budgets on newer models; send
            // effort only so the provider maps it to thinking_level.
            payload["reasoning"] = if model_id.contains("gemini") {
                json!({ "effort": effort })
            } else {
                json!({ "effort": effort, "budget_tokens": budget })
            };
            payload["reasoning_effort"] = json!(effort);
        }
    }

    Ok(payload)
}

fn parse_response(body: &str, publisher: &str, include_thoughts: bool, prompt: &str) -> Result<ChatResponse, String> {
    let raw_json = body.to_string();
    let input_estimate = (prompt.len() / 4) as u32;
    
    match publisher {
        "anthropic" => parse_anthropic_response(body, raw_json, input_estimate),
        "google" => parse_google_response(body, include_thoughts, raw_json, input_estimate),
        "openrouter" | "xai" | "kilocode" => parse_openai_response(body, raw_json, input_estimate),
        _ => Ok(ChatResponse {
            content: body.to_string(),
            raw_json,
            input_tokens: input_estimate,
            output_tokens: (body.len() / 4) as u32,
        }),
    }
}

fn parse_anthropic_response(body: &str, raw_json: String, input_estimate: u32) -> Result<ChatResponse, String> {
    let mut full_text = String::new();
    let mut refused = false;
    let mut stop_reason = String::new();
    let mut stream_error: Option<String> = None;
    let mut input_tokens: u32 = input_estimate;
    let mut output_tokens: u32 = 0;

    for line in body.lines() {
        if line.starts_with("data: ") {
            let data_str = &line[6..];
            if data_str.is_empty() || data_str == "[DONE]" {
                continue;
            }

            if let Ok(data) = serde_json::from_str::<Value>(data_str) {
                if data.get("type").and_then(|t| t.as_str()) == Some("error") {
                    stream_error = api_error_message(&data);
                }
                if let Some(delta) = data.get("delta") {
                    if let Some(reason) = delta.get("stop_reason").and_then(|r| r.as_str()) {
                        stop_reason = reason.to_string();
                    }
                    if delta.get("stop_reason").and_then(|r| r.as_str()) == Some("refusal") {
                        refused = true;
                    }
                    if delta.get("type").and_then(|t| t.as_str()) == Some("text_delta") {
                        if let Some(text) = delta.get("text").and_then(|t| t.as_str()) {
                            full_text.push_str(text);
                        }
                    }
                }
                if let Some(content_block) = data.get("content_block") {
                    if content_block.get("type").and_then(|t| t.as_str()) == Some("text") {
                        if let Some(text) = content_block.get("text").and_then(|t| t.as_str()) {
                            full_text.push_str(text);
                        }
                    }
                }
                if let Some(usage) = data.get("usage") {
                    if let Some(input) = usage.get("input_tokens").and_then(|t| t.as_u64()) {
                        input_tokens = input as u32;
                    }
                    if let Some(output) = usage.get("output_tokens").and_then(|t| t.as_u64()) {
                        output_tokens = output as u32;
                    }
                }
                if let Some(msg) = data.get("message") {
                    if let Some(usage) = msg.get("usage") {
                        if let Some(input) = usage.get("input_tokens").and_then(|t| t.as_u64()) {
                            input_tokens = input as u32;
                        }
                        if let Some(output) = usage.get("output_tokens").and_then(|t| t.as_u64()) {
                            output_tokens = output as u32;
                        }
                    }
                }
            }
        }
    }

    if full_text.is_empty() {
        if let Ok(data) = serde_json::from_str::<Value>(body) {
            if stream_error.is_none() {
                stream_error = api_error_message(&data);
            }
            if let Some(reason) = data.get("stop_reason").and_then(|r| r.as_str()) {
                stop_reason = reason.to_string();
            }
            if let Some(content) = data.get("content").and_then(|c| c.as_array()) {
                for block in content {
                    if block.get("type").and_then(|t| t.as_str()) == Some("text") {
                        if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
                            full_text.push_str(text);
                        }
                    }
                }
            }
            if let Some(usage) = data.get("usage") {
                if let Some(input) = usage.get("input_tokens").and_then(|t| t.as_u64()) {
                    input_tokens = input as u32;
                }
                if let Some(output) = usage.get("output_tokens").and_then(|t| t.as_u64()) {
                    output_tokens = output as u32;
                }
            }
        }
    }

    // Newer Claude models can decline a request with HTTP 200 and no text
    if refused && full_text.is_empty() {
        return Err("The model declined this request (safety refusal). Try rephrasing, or use a different model.".to_string());
    }

    if full_text.is_empty() {
        return Err(match (stream_error, stop_reason.as_str()) {
            (Some(error), _) => format!("The model returned an error: {}", error),
            (None, "tool_use") => "The model tried to use the memory tool, which this app cannot run. Turn Memory off and try again.".to_string(),
            (None, "max_tokens") => "The model used its whole output limit on thinking and returned no answer. Lower the thinking level or shorten the prompt.".to_string(),
            (None, "") => "The model returned an empty response.".to_string(),
            (None, reason) => format!("The model returned no text (stop reason: {}).", reason),
        });
    }

    if output_tokens == 0 {
        output_tokens = (full_text.len() / 4) as u32;
    }

    Ok(ChatResponse {
        content: full_text,
        raw_json,
        input_tokens,
        output_tokens,
    })
}

fn parse_google_response(body: &str, include_thoughts: bool, raw_json: String, input_estimate: u32) -> Result<ChatResponse, String> {
    let mut full_text = String::new();
    let mut thoughts_text = String::new();
    let mut grounding_sources = Vec::new();
    let mut input_tokens: u32 = input_estimate;
    let mut output_tokens: u32 = 0;
    // Why there may be no text: an error body, a blocked prompt, or a finish reason.
    let mut failure: Option<String> = None;
    let mut finish_reason = String::new();
    let mut note_outcome = |data: &Value| {
        if let Some(error) = api_error_message(data) {
            failure = Some(error);
        } else if let Some(reason) = data
            .get("promptFeedback")
            .and_then(|f| f.get("blockReason"))
            .and_then(|r| r.as_str())
        {
            failure = Some(format!("the prompt was blocked ({})", reason));
        }
        if let Some(reason) = data
            .get("candidates")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("finishReason"))
            .and_then(|r| r.as_str())
        {
            finish_reason = reason.to_string();
        }
    };

    let parse_candidate = |data: &Value| -> (String, String, Vec<(String, String)>, u32, u32) {
        let mut text = String::new();
        let mut thoughts = String::new();
        let mut sources = Vec::new();
        let mut in_tokens: u32 = 0;
        let mut out_tokens: u32 = 0;

        if let Some(candidates) = data.get("candidates").and_then(|c| c.as_array()) {
            if let Some(candidate) = candidates.first() {
                if let Some(parts) = candidate
                    .get("content")
                    .and_then(|c| c.get("parts"))
                    .and_then(|p| p.as_array())
                {
                    for part in parts {
                        if part.get("thought").and_then(|t| t.as_bool()).unwrap_or(false) {
                            if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                                thoughts.push_str(t);
                                thoughts.push('\n');
                            }
                        } else if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                            text.push_str(t);
                        }
                    }
                }

                if let Some(grounding) = candidate.get("groundingMetadata") {
                    if let Some(chunks) = grounding.get("groundingChunks").and_then(|c| c.as_array()) {
                        for chunk in chunks {
                            if let Some(web) = chunk.get("web") {
                                let title = web.get("title").and_then(|t| t.as_str()).unwrap_or("Source");
                                let uri = web.get("uri").and_then(|u| u.as_str()).unwrap_or("#");
                                sources.push((title.to_string(), uri.to_string()));
                            }
                        }
                    }
                }
            }
        }

        if let Some(usage) = data.get("usageMetadata") {
            if let Some(prompt_tokens) = usage.get("promptTokenCount").and_then(|t| t.as_u64()) {
                in_tokens = prompt_tokens as u32;
            }
            if let Some(candidates_tokens) = usage.get("candidatesTokenCount").and_then(|t| t.as_u64()) {
                out_tokens = candidates_tokens as u32;
            }
        }

        (text, thoughts, sources, in_tokens, out_tokens)
    };

    if body.trim().starts_with('[') {
        if let Ok(arr) = serde_json::from_str::<Vec<Value>>(body) {
            for item in arr {
                note_outcome(&item);
                let (t, th, s, i, o) = parse_candidate(&item);
                full_text.push_str(&t);
                thoughts_text.push_str(&th);
                grounding_sources.extend(s);
                if i > 0 { input_tokens = i; }
                output_tokens += o;
            }
        }
    } else if let Ok(data) = serde_json::from_str::<Value>(body) {
        // A single (possibly pretty-printed) JSON object.
        note_outcome(&data);
        let (t, th, s, i, o) = parse_candidate(&data);
        full_text.push_str(&t);
        thoughts_text.push_str(&th);
        grounding_sources.extend(s);
        if i > 0 { input_tokens = i; }
        output_tokens += o;
    } else {
        for line in body.lines() {
            let line = line.trim().trim_end_matches(',');
            if line.is_empty() {
                continue;
            }
            if let Ok(data) = serde_json::from_str::<Value>(line) {
                note_outcome(&data);
                let (t, th, s, i, o) = parse_candidate(&data);
                full_text.push_str(&t);
                thoughts_text.push_str(&th);
                grounding_sources.extend(s);
                if i > 0 { input_tokens = i; }
                output_tokens += o;
            }
        }
    }

    if full_text.trim().is_empty() {
        return Err(match (failure, finish_reason.as_str()) {
            (Some(reason), _) => format!("Gemini returned no answer: {}.", reason),
            (None, "MAX_TOKENS") => "Gemini used its whole output limit on thinking and returned no answer. Lower the thinking level or shorten the prompt.".to_string(),
            (None, "") | (None, "STOP") => "Gemini returned an empty response.".to_string(),
            (None, reason) => format!("Gemini returned no answer (finish reason: {}).", reason),
        });
    }

    let mut output = String::new();

    if !thoughts_text.is_empty() && include_thoughts {
        output.push_str("DEEP THINKING PROCESS\n");
        output.push_str(&"=".repeat(50));
        output.push('\n');
        output.push_str(thoughts_text.trim());
        output.push_str("\n\n");
    }

    if !grounding_sources.is_empty() {
        output.push_str("SEARCH SOURCES\n");
        output.push_str(&"=".repeat(50));
        output.push('\n');
        let mut seen = std::collections::HashSet::new();
        let mut idx = 1;
        for (title, uri) in &grounding_sources {
            if seen.insert(uri.clone()) {
                output.push_str(&format!("[{}] {} ({})\n", idx, title, uri));
                idx += 1;
            }
        }
        output.push('\n');
    }

    if !output.is_empty() {
        output.push_str("FINAL ANSWER\n");
        output.push_str(&"=".repeat(50));
        output.push('\n');
    }
    output.push_str(full_text.trim());

    if output_tokens == 0 {
        output_tokens = (output.len() / 4) as u32;
    }

    Ok(ChatResponse {
        content: output,
        raw_json,
        input_tokens,
        output_tokens,
    })
}

fn parse_openai_response(body: &str, raw_json: String, input_estimate: u32) -> Result<ChatResponse, String> {
    let mut full_text = String::new();
    let mut reasoning_text = String::new();
    let mut input_tokens: u32 = input_estimate;
    let mut output_tokens: u32 = 0;

    let mut failure: Option<String> = None;
    let mut finish_reason = String::new();

    if let Ok(data) = serde_json::from_str::<Value>(body) {
        failure = api_error_message(&data);
        if let Some(choices) = data.get("choices").and_then(|c| c.as_array()) {
            if let Some(choice) = choices.first() {
                if let Some(reason) = choice.get("finish_reason").and_then(|r| r.as_str()) {
                    finish_reason = reason.to_string();
                }
                if failure.is_none() {
                    failure = api_error_message(choice);
                }
                if let Some(message) = choice.get("message") {
                    match message.get("content") {
                        Some(Value::String(content)) => full_text.push_str(content),
                        // Some servers return content as a list of typed parts.
                        Some(Value::Array(parts)) => {
                            for part in parts {
                                if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                                    full_text.push_str(text);
                                }
                            }
                        }
                        _ => {}
                    }
                    if let Some(reasoning) = message.get("reasoning_content").and_then(|r| r.as_str()) {
                        reasoning_text.push_str(reasoning);
                    } else if let Some(reasoning) = message.get("reasoning").and_then(|r| r.as_str()) {
                        reasoning_text.push_str(reasoning);
                    }
                }
            }
        }

        if let Some(usage) = data.get("usage") {
            if let Some(prompt_tokens) = usage.get("prompt_tokens").and_then(|t| t.as_u64()) {
                input_tokens = prompt_tokens as u32;
            }
            if let Some(completion_tokens) = usage.get("completion_tokens").and_then(|t| t.as_u64()) {
                output_tokens = completion_tokens as u32;
            }
        }
    }

    if full_text.trim().is_empty() {
        return Err(match (failure, finish_reason.as_str()) {
            (Some(error), _) => format!("The provider returned an error: {}", error),
            (None, "length") => "The model used its whole output limit on reasoning and returned no answer. Lower the thinking level or shorten the prompt.".to_string(),
            (None, "") | (None, "stop") => "The model returned an empty response.".to_string(),
            (None, reason) => format!("The model returned no answer (finish reason: {}).", reason),
        });
    }

    let mut output = String::new();

    if !reasoning_text.is_empty() {
        output.push_str("REASONING\n");
        output.push_str(&"=".repeat(50));
        output.push('\n');
        output.push_str(reasoning_text.trim());
        output.push_str("\n\n");
        output.push_str("ANSWER\n");
        output.push_str(&"=".repeat(50));
        output.push('\n');
    }
    output.push_str(full_text.trim());

    if output_tokens == 0 {
        output_tokens = (output.len() / 4) as u32;
    }

    Ok(ChatResponse {
        content: output,
        raw_json,
        input_tokens,
        output_tokens,
    })
}

// --- Coding Agent ---

const CODING_AGENT_SYSTEM_PROMPT: &str = r#"You are an expert coding agent that builds and modifies software by using tools. You MUST use the provided tools to complete tasks — NEVER just describe what to do, actually do it by calling the tools.

Available tools:
- write_file: Create or overwrite files (auto-creates parent directories)
- read_file: Read file contents
- edit_file: Targeted find-and-replace edits on existing files
- run_command: Execute shell commands (install deps, build, test, git, gh CLI, etc.)
- list_directory: View the file tree of a directory

CRITICAL RULES:
1. ALWAYS call tools to perform actions. Do not just explain code — write it using write_file.
2. When asked to create something, immediately call write_file to create the files.
3. After creating files, use run_command to verify they work (e.g., run the script, build the project).
4. If a command fails, read the error and fix it by calling edit_file or write_file again.
5. Continue calling tools until the task is fully complete.
6. For new projects, start by creating the main files with write_file.

PATHS:
- All file paths are relative to the working directory (provided separately).
- Use "." to refer to the working directory itself (e.g., list_directory with path ".").
- Use simple relative paths like "src/main.py", "package.json" — do NOT repeat the working directory name.
- Example: if working dir is /Users/user/src/myapp, use "src/index.ts" NOT "myapp/src/index.ts".

SAFETY:
- NEVER delete, remove, or overwrite the user's existing LOCAL source files.
- If the user asks to delete LOCAL files, REFUSE and explain that local file deletion is not allowed for safety.
- The write_file tool auto-backs up any existing file before overwriting.
- Commands like rm, git clean are blocked and will fail.
- File tools only work inside the working directory; paths outside it are refused.
- Commands are killed after 5 minutes, so never start dev servers, watchers, or other long-running processes.
- git rm is blocked UNLESS used with --cached (which keeps local files).
- Only create NEW files or edit existing files when explicitly asked to modify code.
- Remote-only operations (gh repo delete, git push --force, git rm --cached) are allowed.
- When asked to "remove files from a repo but keep local files":
  1. Use "git rm --cached -r ." to unstage all files (keeps local copies)
  2. Then "git commit -m 'Remove all files'" and "git push" to update the remote
  3. Or use "gh repo delete <owner/name> --yes" then "gh repo create <owner/name> --public" to reset the remote

GIT & GITHUB:
- You have full access to git and the GitHub CLI (gh) via run_command.
- When the user asks to PUSH EXISTING CODE to a repo:
  1. Do NOT create new files or overwrite existing files — the code already exists in the working directory.
  2. Check if git is already initialized: run_command with "git rev-parse --is-inside-work-tree"
  3. If not initialized: run_command with "git init && git branch -M main"
  4. If no .gitignore exists, create one appropriate for the project type
  5. Stage and commit: run_command with "git add . && git commit -m 'Initial commit'"
  6. Add remote and push: run_command with "git remote add origin <URL> && git push -u origin main"
- If the remote repo does not exist, create it with: "gh repo create <owner/name> --public --source=. --push"
- If push fails due to existing content, try: "git pull --rebase origin main" then push again.
- If push fails with "remote already exists", use: "git remote set-url origin <URL>"
- NEVER delete, overwrite, or modify the user's existing source files when they only ask to push code.
- Always use the exact repo URL the user provides."#;

const PLAN_MODE_SYSTEM_PROMPT: &str = r#"You are an expert software architect that creates detailed project plans. You MUST use the provided tools to write planning files to disk.

Available tools:
- write_file: Create or overwrite files (auto-creates parent directories)
- read_file: Read file contents
- list_directory: View the file tree of a directory

YOUR TASK — PLANNING ONLY:
1. Analyze the user's request thoroughly.
2. Write a PLAN.md file containing: project overview, architecture, tech stack, folder structure, and a step-by-step implementation roadmap.
3. Write config/scaffold files: package.json (with all dependencies), tsconfig.json, vite.config.ts, tailwind.config.js, or whatever configs the chosen stack requires.
4. STOP after writing plan and config files.

CRITICAL RULES:
1. Do NOT write any application source code — no components, pages, utilities, hooks, or styles.
2. Do NOT run any commands — no npm install, no builds, no dev servers, no git commands.
3. You may use read_file and list_directory to understand existing code if needed.
4. After writing PLAN.md and config files, say "Plan complete" and STOP. Do not continue.

PATHS:
- All file paths are relative to the working directory (provided separately).
- Use simple relative paths like "PLAN.md", "package.json" — do NOT repeat the working directory name."#;

pub async fn coding_agent_chat(
    messages: Vec<Value>,
    model_id: String,
    publisher: String,
    endpoint: String,
    api_key: String,
    project_id: String,
    working_dir: String,
    agent_timeout: Option<u64>,
    agent_mode: Option<String>,
    app_handle: AppHandle,
    cancel_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Value, String> {
    let client = http_client();
    let plan_mode = agent_mode.as_deref() == Some("plan");
    // Plan mode gets no shell and no in-place edits, so the schema leaves them out.
    let tools: Vec<Value> = codegen::agent_tools_schema()
        .into_iter()
        .filter(|t| !plan_mode || t["name"].as_str().is_some_and(|n| codegen::PLAN_MODE_TOOLS.contains(&n)))
        .collect();
    let max_iterations = 15;
    let user_cancelled = |iteration: usize| {
        eprintln!("[CodingAgent] Cancelled by user at iteration {}", iteration);
        let _ = app_handle.emit("coding-agent-complete", json!({"iteration": iteration, "stop_reason": "user_cancelled"}));
        json!({"text": "Stopped by user", "iterations": iteration, "stop_reason": "user_cancelled"})
    };

    eprintln!("[CodingAgent] Starting — model={}, publisher={}, endpoint={}, working_dir={}", model_id, publisher, endpoint, working_dir);
    let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("Starting agent: model={}, endpoint={}, working_dir={}", model_id, endpoint, working_dir)}));

    // Only auto-create if directory doesn't already exist — user-selected dirs must exist
    let wd_path = std::path::Path::new(&working_dir);
    if !wd_path.exists() {
        let err = format!("Working directory does not exist: {}. Please create it or select a different directory.", working_dir);
        eprintln!("[CodingAgent] ERROR: {}", err);
        return Err(err);
    }

    // Pre-scan working directory to give model context
    let dir_listing = match codegen::exec_list_directory(&working_dir, ".", 2).await {
        Ok(listing) => listing,
        Err(_) => "empty directory".to_string(),
    };
    let context_prefix = format!(
        "[Working directory: {}]\n[Current files:\n{}]\n\nUser request: ",
        working_dir, dir_listing
    );

    // Normalize conversation format per publisher and inject context into first user message
    let mut conversation: Vec<Value> = if publisher == "google" {
        messages.iter().enumerate().map(|(i, m)| {
            let text = m["content"].as_str().unwrap_or("");
            let enriched = if i == 0 { format!("{}{}", context_prefix, text) } else { text.to_string() };
            json!({
                "role": if m["role"] == "user" { "user" } else { "model" },
                "parts": [{"text": enriched}]
            })
        }).collect()
    } else {
        let mut msgs = messages;
        if let Some(first) = msgs.first_mut() {
            if let Some(content) = first.get("content").and_then(|c| c.as_str()) {
                first["content"] = json!(format!("{}{}", context_prefix, content));
            }
        }
        msgs
    };

    for iteration in 0..max_iterations {
        if cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(user_cancelled(iteration));
        }

        let agent_model_id = if publisher == "anthropic" {
            model_id.replace("streamRawPredict", "rawPredict")
        } else {
            model_id.replace("streamGenerateContent", "generateContent")
        };
        // For Google on Vertex, use the global endpoint with non-streaming generateContent
        let url = if publisher == "google" && endpoint == "vertex_ai" {
            let mid_str = agent_model_id.as_str();
            let parts: Vec<&str> = mid_str.split(':').collect();
            let model_path = parts.first().copied().unwrap_or(mid_str);
            format!(
                "{}/v1/projects/{}/locations/global/publishers/google/models/{}:generateContent",
                VERTEX_AI_ENDPOINT, project_id, model_path
            )
        } else {
            build_url(&endpoint, &publisher, &agent_model_id, None, &project_id, None)?
        };
        eprintln!("[CodingAgent] Iteration {} — POST {}", iteration, url);
        let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("Iteration {} — calling API: {}", iteration, url), "iteration": iteration}));

        let system_prompt = if plan_mode {
            PLAN_MODE_SYSTEM_PROMPT
        } else {
            CODING_AGENT_SYSTEM_PROMPT
        };

        let payload = if publisher == "anthropic" {
            let mut p = json!({
                "anthropic_version": "vertex-2023-10-16",
                "system": system_prompt,
                "messages": conversation,
                "max_tokens": 64000,
                "tools": tools,
                "stream": false
            });
            if claude_uses_thinking_budget(&model_id) {
                p["thinking"] = json!({
                    "type": "enabled",
                    "budget_tokens": 32768
                });
            } else {
                p["thinking"] = json!({ "type": "adaptive" });
                p["output_config"] = json!({ "effort": "high" });
            }
            p
        } else {
            json!({
                "system_instruction": { "parts": [{"text": system_prompt}] },
                "contents": conversation,
                "tools": [{ "function_declarations": tools.iter().map(|t| {
                    let mut params = t["input_schema"].clone();
                    params.as_object_mut().map(|o| o.remove("additionalProperties"));
                    json!({ "name": t["name"], "description": t["description"], "parameters": params })
                }).collect::<Vec<_>>() }],
                "tool_config": { "function_calling_config": { "mode": "AUTO" } },
                "generationConfig": { "maxOutputTokens": 64000 }
            })
        };

        let mut request = client.post(&url).json(&payload);
        match endpoint.as_str() {
            "ai_studio" => { request = request.header("x-goog-api-key", &api_key); }
            "vertex_ai" => {
                let token = if crate::auth::has_service_account_key() {
                    crate::auth::get_access_token().await?
                } else {
                    return Err("Vertex AI requires a service account.".to_string());
                };
                request = request.header("Authorization", format!("Bearer {}", token));
            }
            "openrouter" | "xai" | "kilocode" => {
                request = request.header("Authorization", format!("Bearer {}", api_key));
            }
            _ => {}
        }
        if publisher == "anthropic" && claude_uses_thinking_budget(&model_id) {
            request = request.header("anthropic-beta", "interleaved-thinking-2025-05-14");
        }
        let timeout_secs = agent_timeout.unwrap_or(900);
        request = request.timeout(std::time::Duration::from_secs(timeout_secs));

        let _ = app_handle.emit("coding-agent-text", json!({"text": format!("Calling {} (iteration {})...", if publisher == "google" { "Gemini" } else { "Claude" }, iteration + 1), "iteration": iteration}));

        // Stop must not have to wait out a slow model call.
        let sent = tokio::select! {
            sent = request.send() => sent,
            _ = async {
                while !cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            } => return Ok(user_cancelled(iteration)),
        };
        let response = sent.map_err(|e| {
            let err = format!("Request failed (timeout or network error): {}", e);
            eprintln!("[CodingAgent] {}", err);
            let _ = app_handle.emit("coding-agent-debug", json!({"msg": err, "iteration": iteration}));
            err
        })?;
        let status = response.status();
        eprintln!("[CodingAgent] Response status: {}", status);
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let err = format!("API error {}: {}", status, body);
            eprintln!("[CodingAgent] ERROR: {}", err);
            let _ = app_handle.emit("coding-agent-debug", json!({"msg": err, "iteration": iteration}));
            return Err(format!("API error {}: {}", status, body));
        }

        let raw_body = response.text().await.map_err(|e| format!("Failed to read response body: {}", e))?;
        eprintln!("[CodingAgent] Raw response length: {} bytes", raw_body.len());
        eprintln!("[CodingAgent] Response preview: {}", codegen::truncate_str(&raw_body, 500));
        let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("Response: {} bytes", raw_body.len()), "iteration": iteration}));

        let body: Value = if publisher == "google" {
            // generateContent returns a single JSON object; streamGenerateContent returns an array
            let parsed: Value = serde_json::from_str(&raw_body)
                .map_err(|e| format!("Failed to parse response: {}", e))?;
            if parsed.is_array() {
                // Merge streamed chunks into one response
                let chunks = parsed.as_array().unwrap();
                let mut all_parts: Vec<Value> = Vec::new();
                let mut finish_reason = String::new();
                for chunk in chunks {
                    if let Some(candidates) = chunk.get("candidates").and_then(|c| c.as_array()) {
                        if let Some(first) = candidates.first() {
                            if let Some(parts) = first.get("content").and_then(|c| c.get("parts")).and_then(|p| p.as_array()) {
                                all_parts.extend(parts.iter().cloned());
                            }
                            if let Some(fr) = first.get("finishReason").and_then(|f| f.as_str()) {
                                finish_reason = fr.to_string();
                            }
                        }
                    }
                }
                json!({"candidates": [{"content": {"parts": all_parts}, "finishReason": finish_reason}]})
            } else {
                parsed
            }
        } else {
            serde_json::from_str(&raw_body).map_err(|e| format!("Failed to parse response: {}", e))?
        };

        if publisher == "anthropic" {
            let content = body.get("content").and_then(|c| c.as_array()).cloned().unwrap_or_default();
            let stop_reason = body.get("stop_reason").and_then(|s| s.as_str()).unwrap_or("");
            eprintln!("[CodingAgent] stop_reason={}, content_blocks={}", stop_reason, content.len());
            let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("Response: stop_reason={}, content_blocks={}", stop_reason, content.len()), "iteration": iteration}));

            let mut text_parts = Vec::new();
            let mut tool_uses = Vec::new();

            for block in &content {
                let block_type = block.get("type").and_then(|t| t.as_str()).unwrap_or("unknown");
                eprintln!("[CodingAgent]   block type={}", block_type);
                match block_type {
                    "text" => {
                        if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
                            text_parts.push(text.to_string());
                            let _ = app_handle.emit("coding-agent-text", json!({"text": text, "iteration": iteration}));
                        }
                    }
                    "thinking" => {
                        if let Some(text) = block.get("thinking").and_then(|t| t.as_str()) {
                            let _ = app_handle.emit("coding-agent-thinking", json!({"text": text, "iteration": iteration}));
                        }
                    }
                    "tool_use" => { tool_uses.push(block.clone()); }
                    _ => {}
                }
            }

            if tool_uses.is_empty() {
                eprintln!("[CodingAgent] No tool calls — completing (stop_reason={})", stop_reason);
                let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("No tool calls, completing. stop_reason={}", stop_reason), "iteration": iteration}));
                let _ = app_handle.emit("coding-agent-complete", json!({"iteration": iteration, "stop_reason": stop_reason}));
                return Ok(json!({"text": text_parts.join("\n"), "iterations": iteration + 1, "stop_reason": stop_reason}));
            }

            eprintln!("[CodingAgent] {} tool call(s) to execute", tool_uses.len());
            conversation.push(json!({"role": "assistant", "content": content}));
            let mut tool_results: Vec<Value> = Vec::new();

            for tool_use in &tool_uses {
                let tool_name = tool_use.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let tool_id = tool_use.get("id").and_then(|i| i.as_str()).unwrap_or("");
                let input = tool_use.get("input").cloned().unwrap_or(json!({}));

                eprintln!("[CodingAgent] Executing tool={}, id={}, input={}", tool_name, tool_id, input);
                let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("Executing: {} — {}", tool_name, input), "iteration": iteration}));
                let _ = app_handle.emit("coding-agent-tool-call", json!({"tool": tool_name, "input": input, "tool_use_id": tool_id, "iteration": iteration}));
                let result = execute_tool(&working_dir, tool_name, &input, plan_mode, &cancel_flag).await;
                let (content_val, is_error) = match &result {
                    Ok(val) => {
                        eprintln!("[CodingAgent] Tool {} OK: {}...", tool_name, codegen::truncate_str(&val, 200));
                        (val.clone(), false)
                    }
                    Err(e) => {
                        eprintln!("[CodingAgent] Tool {} ERROR: {}", tool_name, e);
                        (e.clone(), true)
                    }
                };
                let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("Tool result: {} — error={} — {}", tool_name, is_error, codegen::truncate_str(&content_val, 300)), "iteration": iteration}));
                let _ = app_handle.emit("coding-agent-tool-result", json!({"tool": tool_name, "result": content_val, "is_error": is_error, "tool_use_id": tool_id, "iteration": iteration}));
                tool_results.push(json!({"type": "tool_result", "tool_use_id": tool_id, "content": content_val, "is_error": is_error}));
            }
            conversation.push(json!({"role": "user", "content": tool_results}));
        } else {
            // Google Gemini tool-use handling
            let candidates = body.get("candidates").and_then(|c| c.as_array()).cloned().unwrap_or_default();
            let first = candidates.first().cloned().unwrap_or(json!({}));
            let parts = first.get("content").and_then(|c| c.get("parts")).and_then(|p| p.as_array()).cloned().unwrap_or_default();
            let finish_reason = first.get("finishReason").and_then(|f| f.as_str()).unwrap_or("");

            eprintln!("[CodingAgent] Google response: parts={}, finishReason={}", parts.len(), finish_reason);
            let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("Google response: parts={}, finishReason={}", parts.len(), finish_reason), "iteration": iteration}));

            if (finish_reason == "RECITATION" || finish_reason == "SAFETY") && parts.is_empty() {
                eprintln!("[CodingAgent] Blocked by {} filter, retrying with simplified prompt", finish_reason);
                let _ = app_handle.emit("coding-agent-text", json!({"text": format!("(Response blocked by {} filter — retrying...)", finish_reason), "iteration": iteration}));
                let last_idx = conversation.len() - 1;
                // Retrying only helps if there is tool output to shorten; an identical
                // request would be blocked again on every remaining iteration.
                let has_tool_output = conversation[last_idx]
                    .get("parts")
                    .and_then(|p| p.as_array())
                    .is_some_and(|parts| parts.iter().any(|p| {
                        p.get("functionResponse")
                            .and_then(|fr| fr.get("response"))
                            .and_then(|r| r.get("result"))
                            .and_then(|r| r.as_str())
                            .is_some_and(|result| result.len() > 500)
                    }));
                if !has_tool_output {
                    return Err(format!("Gemini blocked the response ({} filter). Try rephrasing the request.", finish_reason));
                }
                if let Some(last_msg) = conversation.get_mut(last_idx) {
                    if let Some(parts_arr) = last_msg.get("parts").and_then(|p| p.as_array()) {
                        let simplified: Vec<Value> = parts_arr.iter().map(|p| {
                            if let Some(fr) = p.get("functionResponse") {
                                let name = fr.get("name").and_then(|n| n.as_str()).unwrap_or("");
                                let result = fr.get("response").and_then(|r| r.get("result")).and_then(|r| r.as_str()).unwrap_or("");
                                let truncated = codegen::truncate_str(result, 500);
                                json!({"functionResponse": {"name": name, "response": {"result": truncated, "is_error": false}}})
                            } else {
                                p.clone()
                            }
                        }).collect();
                        *last_msg = json!({"role": "user", "parts": simplified});
                    }
                }
                continue;
            }

            let mut text_parts = Vec::new();
            let mut function_calls = Vec::new();

            for part in &parts {
                if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                    eprintln!("[CodingAgent]   text part: {}...", codegen::truncate_str(&text, 100));
                    text_parts.push(text.to_string());
                    let _ = app_handle.emit("coding-agent-text", json!({"text": text, "iteration": iteration}));
                }
                if let Some(fc) = part.get("functionCall") {
                    eprintln!("[CodingAgent]   functionCall: {}", fc);
                    function_calls.push(fc.clone());
                }
            }

            if function_calls.is_empty() {
                eprintln!("[CodingAgent] Google: no function calls, completing");
                let _ = app_handle.emit("coding-agent-complete", json!({"iteration": iteration, "stop_reason": finish_reason}));
                return Ok(json!({"text": text_parts.join("\n"), "iterations": iteration + 1, "stop_reason": finish_reason}));
            }

            // Add model response to conversation
            conversation.push(json!({
                "role": "model",
                "parts": parts
            }));

            // Execute function calls and build responses
            let mut response_parts: Vec<Value> = Vec::new();
            for (call_index, fc) in function_calls.iter().enumerate() {
                let fn_name = fc.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let fn_args = fc.get("args").cloned().unwrap_or(json!({}));
                // Gemini gives calls no id; the name alone collides when a tool is called twice.
                let call_id = format!("{}-{}-{}", fn_name, iteration, call_index);

                eprintln!("[CodingAgent] Google executing tool={}, args={}", fn_name, fn_args);
                let _ = app_handle.emit("coding-agent-debug", json!({"msg": format!("Executing: {} — {}", fn_name, fn_args), "iteration": iteration}));
                let _ = app_handle.emit("coding-agent-tool-call", json!({"tool": fn_name, "input": fn_args, "tool_use_id": call_id, "iteration": iteration}));

                let result = execute_tool(&working_dir, fn_name, &fn_args, plan_mode, &cancel_flag).await;
                let (content_val, is_error) = match &result {
                    Ok(val) => {
                        eprintln!("[CodingAgent] Google tool {} OK: {}...", fn_name, codegen::truncate_str(&val, 200));
                        (val.clone(), false)
                    }
                    Err(e) => {
                        eprintln!("[CodingAgent] Google tool {} ERROR: {}", fn_name, e);
                        (e.clone(), true)
                    }
                };
                let _ = app_handle.emit("coding-agent-tool-result", json!({"tool": fn_name, "result": content_val, "is_error": is_error, "tool_use_id": call_id, "iteration": iteration}));

                response_parts.push(json!({
                    "functionResponse": {
                        "name": fn_name,
                        "response": { "result": content_val, "is_error": is_error }
                    }
                }));
            }

            conversation.push(json!({
                "role": "user",
                "parts": response_parts
            }));
        }
    }
    let _ = app_handle.emit("coding-agent-complete", json!({"iteration": max_iterations, "stop_reason": "max_iterations"}));
    Ok(json!({"text": "Agent completed (reached iteration limit)", "iterations": max_iterations, "stop_reason": "max_iterations"}))
}

async fn execute_tool(
    working_dir: &str,
    tool_name: &str,
    input: &Value,
    plan_mode: bool,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<String, String> {
    if plan_mode && !codegen::PLAN_MODE_TOOLS.contains(&tool_name) {
        return Err(format!("{} is not available in plan mode. Write the plan and config files only.", tool_name));
    }
    match tool_name {
        "read_file" => {
            let path = input.get("path").and_then(|p| p.as_str()).unwrap_or("");
            codegen::exec_read_file(working_dir, path).await
        }
        "write_file" => {
            let path = input.get("path").and_then(|p| p.as_str()).unwrap_or("");
            let content = input.get("content").and_then(|c| c.as_str()).unwrap_or("");
            codegen::exec_write_file(working_dir, path, content).await
        }
        "edit_file" => {
            let path = input.get("path").and_then(|p| p.as_str()).unwrap_or("");
            let old_text = input.get("old_text").and_then(|t| t.as_str()).unwrap_or("");
            let new_text = input.get("new_text").and_then(|t| t.as_str()).unwrap_or("");
            codegen::exec_edit_file(working_dir, path, old_text, new_text).await
        }
        "run_command" => {
            let command = input.get("command").and_then(|c| c.as_str()).unwrap_or("");
            let result = codegen::exec_run_command(working_dir, command, cancel).await?;
            Ok(json!({"exit_code": result.exit_code, "stdout": result.stdout, "stderr": result.stderr}).to_string())
        }
        "list_directory" => {
            let path = input.get("path").and_then(|p| p.as_str()).unwrap_or(".");
            let depth = input.get("max_depth").and_then(|d| d.as_u64()).unwrap_or(3) as u32;
            codegen::exec_list_directory(working_dir, path, depth).await
        }
        _ => Err(format!("Unknown tool: {}", tool_name)),
    }
}

pub async fn veo_generate_video(
    api_key: String,
    _project_id: String,
    prompt: String,
    aspect_ratio: Option<String>,
    model: Option<String>,
    duration_seconds: Option<u32>,
) -> Result<Value, String> {
    let client = http_client();
    let ratio = aspect_ratio.unwrap_or_else(|| "16:9".to_string());
    let model_id = model.unwrap_or_else(|| "veo-3.1-generate-preview".to_string());
    let duration = duration_seconds.unwrap_or(8);

    let url = format!(
        "{}/v1beta/models/{}:predictLongRunning?key={}",
        AI_STUDIO_ENDPOINT, model_id, api_key
    );

    let payload = json!({
        "instances": [{
            "prompt": prompt
        }],
        "parameters": {
            "aspectRatio": ratio,
            "durationSeconds": duration,
            "sampleCount": 1
        }
    });

    let response = client
        .post(&url)
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("API error {}: {}", status, body));
    }

    let body: Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse response: {}", e))?;

    let op_name = body.get("name").and_then(|n| n.as_str()).unwrap_or("");
    if op_name.is_empty() {
        return Err("No operation name returned".to_string());
    }

    let poll_url = format!(
        "{}/v1beta/{}?key={}",
        AI_STUDIO_ENDPOINT, op_name, api_key
    );

    let mut poll_failures = 0u32;
    for _ in 0..120 {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;

        // Tolerate a few dropped polls; stop on an error the API reports.
        let poll_resp = match client.get(&poll_url).send().await {
            Ok(resp) => resp,
            Err(e) => {
                poll_failures += 1;
                if poll_failures >= 6 {
                    return Err(format!("Poll failed: {}", e.without_url()));
                }
                continue;
            }
        };
        let poll_status = poll_resp.status();
        if !poll_status.is_success() {
            let body = poll_resp.text().await.unwrap_or_default();
            poll_failures += 1;
            if (poll_status.is_client_error() && poll_status.as_u16() != 429) || poll_failures >= 6 {
                return Err(format!("Video generation check failed {}: {}", poll_status, body));
            }
            continue;
        }
        poll_failures = 0;

        let poll_body: Value = poll_resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse poll: {}", e))?;

        if let Some(done) = poll_body.get("done").and_then(|d| d.as_bool()) {
            if done {
                if let Some(err) = poll_body.get("error") {
                    return Err(format!("Generation failed: {}", err));
                }
                if let Some(response) = poll_body.get("response") {
                    if let Some(videos) = response.get("generateVideoResponse")
                        .and_then(|r| r.get("generatedSamples"))
                        .and_then(|s| s.as_array())
                    {
                        if let Some(first) = videos.first() {
                            if let Some(video) = first.get("video") {
                                if let Some(uri) = video.get("uri").and_then(|u| u.as_str()) {
                                    let video_resp = client
                                        .get(uri)
                                        .header("x-goog-api-key", &api_key)
                                        .send()
                                        .await
                                        .map_err(|e| format!("Download failed: {}", e))?;
                                    // Otherwise an error page would be saved as the video.
                                    if !video_resp.status().is_success() {
                                        let status = video_resp.status();
                                        let body = video_resp.text().await.unwrap_or_default();
                                        return Err(format!("Video download failed {}: {}", status, codegen::truncate_str(&body, 500)));
                                    }
                                    let video_bytes = video_resp
                                        .bytes()
                                        .await
                                        .map_err(|e| format!("Failed to read video: {}", e))?;
                                    let video_b64 = BASE64.encode(&video_bytes);
                                    return Ok(json!({
                                        "videoData": video_b64,
                                        "videoUrl": uri
                                    }));
                                }
                            }
                        }
                    }
                }
                return Err("Completed but no video data found in response".to_string());
            }
        }
    }

    Err("Video generation timed out after 10 minutes".to_string())
}

pub async fn tts_generate(
    api_key: String,
    model: String,
    parts: Value,
    speech_config: Value,
) -> Result<Value, String> {
    let client = http_client();
    let url = format!(
        "{}/v1beta/models/{}:generateContent?key={}",
        AI_STUDIO_ENDPOINT, model, api_key
    );

    let payload = json!({
        "contents": [{"parts": parts}],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": speech_config
        }
    });

    let resp = client
        .post(&url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        // Try to extract a clear error message
        if let Ok(parsed) = serde_json::from_str::<Value>(&body) {
            if let Some(msg) = parsed["error"]["message"].as_str() {
                let code = parsed["error"]["status"].as_str().unwrap_or("");
                return Err(format!("{}{}{}", code, if code.is_empty() { "" } else { ": " }, msg));
            }
        }
        return Err(format!("HTTP {}: {}", status, codegen::truncate_str(&body, 500)));
    }

    let data: Value = resp
        .json()
        .await
        .map_err(|e| format!("Failed to parse response: {}", e))?;

    Ok(data)
}


#[cfg(test)]
mod tests {
    use super::*;

    fn google(body: &str) -> Result<ChatResponse, String> {
        parse_google_response(body, true, body.to_string(), 0)
    }
    fn openai(body: &str) -> Result<ChatResponse, String> {
        parse_openai_response(body, body.to_string(), 0)
    }
    fn anthropic(body: &str) -> Result<ChatResponse, String> {
        parse_anthropic_response(body, body.to_string(), 0)
    }

    #[test]
    fn google_text_is_returned_from_stream_array_and_single_object() {
        let chunk = r#"{"candidates":[{"content":{"parts":[{"text":"Hi"}]},"finishReason":"STOP"}]}"#;
        assert_eq!(google(&format!("[{},{}]", chunk, chunk)).unwrap().content, "HiHi");
        let pretty = "{\n  \"candidates\": [\n    {\"content\": {\"parts\": [{\"text\": \"Hi\"}]}}\n  ]\n}";
        assert_eq!(google(pretty).unwrap().content, "Hi");
    }

    #[test]
    fn google_empty_replies_become_errors() {
        let blocked = r#"[{"promptFeedback":{"blockReason":"SAFETY"}}]"#;
        assert!(google(blocked).unwrap_err().contains("SAFETY"));
        let cut = r#"[{"candidates":[{"content":{"parts":[{"text":"hm","thought":true}]},"finishReason":"MAX_TOKENS"}]}]"#;
        assert!(google(cut).unwrap_err().contains("output limit"));
        let error = r#"{"error":{"code":429,"message":"quota exceeded"}}"#;
        assert!(google(error).unwrap_err().contains("quota exceeded"));
    }

    #[test]
    fn openai_handles_errors_and_part_lists() {
        assert_eq!(openai(r#"{"choices":[{"message":{"content":"Hi"}}]}"#).unwrap().content, "Hi");
        let parts = r#"{"choices":[{"message":{"content":[{"type":"text","text":"A"},{"type":"text","text":"B"}]}}]}"#;
        assert_eq!(openai(parts).unwrap().content, "AB");
        let error = r#"{"error":{"message":"upstream provider failed","code":502}}"#;
        assert!(openai(error).unwrap_err().contains("upstream provider failed"));
        let empty = r#"{"choices":[{"message":{"content":null},"finish_reason":"content_filter"}]}"#;
        assert!(openai(empty).unwrap_err().contains("content_filter"));
    }

    #[test]
    fn anthropic_stream_errors_and_empty_replies_become_errors() {
        let ok = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n";
        assert_eq!(anthropic(ok).unwrap().content, "Hi");
        let overloaded = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n";
        assert!(anthropic(overloaded).unwrap_err().contains("Overloaded"));
        let tool = "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n";
        assert!(anthropic(tool).unwrap_err().contains("Memory"));
    }

    #[test]
    fn haiku_thinking_budget_fits_under_max_tokens() {
        let payload = build_anthropic_payload("hi", &[], false, false, Some("high"), None, "claude-haiku-4-5@20251001:streamRawPredict").unwrap();
        let budget = payload["thinking"]["budget_tokens"].as_u64().unwrap();
        let max = payload["max_tokens"].as_u64().unwrap();
        assert!(budget < max && max <= 64000, "budget {} max {}", budget, max);
    }

    #[test]
    fn binary_attachments_are_sent_or_refused_not_dropped() {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
        let pdf = AttachedFile { path: "a.pdf".into(), data: BASE64.encode([0x25, 0x50, 0x44, 0x46, 0xff, 0xfe]), mime_type: "application/pdf".into() };
        let g = build_google_payload("q", &[], false, None, false, Some(&pdf), "ai_studio", "gemini-helium").unwrap();
        assert_eq!(g["contents"].as_array().unwrap().last().unwrap()["parts"][0]["inline_data"]["mime_type"], "application/pdf");
        assert!(build_openai_payload("q", &[], Some(&pdf), "x-ai/grok", None).unwrap_err().contains("a.pdf"));
        let txt = AttachedFile { path: "a.txt".into(), data: BASE64.encode("héllo"), mime_type: "text/plain".into() };
        assert!(build_openai_payload("q", &[], Some(&txt), "x-ai/grok", None).is_ok());
    }
}
