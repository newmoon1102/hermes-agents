use crate::error::err;
use crate::hermes::client::{self, Auth, ChatEvent, ChatParams, ChatSink, HermesConfig};
use crate::model::*;
use crate::secrets;
use crate::state::{AppState, StreamHandle};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

/// Forwards chat events to the webview as the T2 §3.2 events.
pub struct TauriSink {
    app: AppHandle,
    stream_id: String,
}

impl ChatSink for TauriSink {
    fn emit(&self, ev: ChatEvent) {
        let id = self.stream_id.clone();
        let _ = match ev {
            ChatEvent::Status(state) => self.app.emit("run:status", RunStatusEvent { stream_id: id, state, at: crate::util::now_rfc3339() }),
            ChatEvent::Delta { seq, text } => self.app.emit("chat:delta", ChatDeltaEvent { stream_id: id, seq, text }),
            ChatEvent::Tool(raw) => self.app.emit("chat:tool", ChatToolEvent { stream_id: id, raw }),
            ChatEvent::Done { finish_reason, session_id, usage } => {
                self.app.emit("chat:done", ChatDoneEvent { stream_id: id, finish_reason, session_id, usage })
            }
            ChatEvent::Error(error) => self.app.emit("chat:error", ChatErrorEvent { stream_id: id, error }),
        };
    }
}

#[tauri::command]
pub async fn chat_send(app: AppHandle, state: State<'_, AppState>, req: ChatSendRequest) -> Result<ChatStarted, CommandError> {
    if req.messages.is_empty() {
        return Err(err(ErrorCode::EConfig, "no messages to send"));
    }
    let s = state.settings();
    let provider = s.chat_provider;
    let claude = provider == ChatProvider::Anthropic;
    let cfg = if claude { None } else { Some(HermesConfig::api_from_settings(&s)?) };
    let key = secrets::get(if claude { SecretSlotName::AnthropicKey } else { SecretSlotName::ApiKey });
    if claude && key.is_none() {
        return Err(err(ErrorCode::EConfig, "Anthropic API key is not set (Settings > Claude)"));
    }
    let claude_cfg = crate::anthropic::AnthropicConfig::from_settings(&s);
    let claude_model = s.anthropic_model.trim().to_string();
    let stream_id = uuid::Uuid::new_v4().to_string();
    let sink: Arc<dyn ChatSink> = Arc::new(TauriSink { app: app.clone(), stream_id: stream_id.clone() });
    let task_sink = sink.clone();
    let sid = stream_id.clone();
    let explicit_model = req.model.clone().or(s.model.clone());
    let models_path = s.endpoints.models.clone();
    // Start gate: the task does nothing (and so cannot reach its `remove`) until the handle is in
    // the map, so a fast-failing stream can never leave a stale entry behind (review F7).
    let (registered_tx, registered_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tauri::async_runtime::spawn(async move {
        if registered_rx.await.is_err() {
            return;
        }
        if claude {
            let model = req.model.clone().filter(|m| m.starts_with("claude-")).unwrap_or(claude_model);
            let _ = crate::anthropic::stream_chat(&claude_cfg, key.as_deref().unwrap_or_default(), &model, &req.messages, task_sink.as_ref()).await;
            let st = app.state::<AppState>();
            st.streams.lock().unwrap_or_else(|p| p.into_inner()).remove(&sid);
            return;
        }
        let Some(cfg) = cfg else { return };
        let model = match explicit_model {
            Some(m) => m,
            None => {
                let auth = key.as_deref().map(Auth::Bearer).unwrap_or(Auth::None);
                match client::get_json(&cfg, auth, &models_path, None).await {
                    Ok(v) => client::model_ids(&v).into_iter().next().unwrap_or_else(|| "hermes-agent".to_string()),
                    Err(_) => "hermes-agent".to_string(),
                }
            }
        };
        let params = ChatParams { messages: req.messages, session_id: req.session_id, model };
        let _ = client::stream_chat(&cfg, key.as_deref(), &params, task_sink.as_ref()).await;
        let st = app.state::<AppState>();
        st.streams.lock().unwrap_or_else(|p| p.into_inner()).remove(&sid);
    });
    state.streams.lock().unwrap_or_else(|p| p.into_inner()).insert(stream_id.clone(), StreamHandle { task, sink });
    // Open the gate only after the insert (and after the lock is released).
    let _ = registered_tx.send(());
    Ok(ChatStarted { stream_id })
}

#[tauri::command]
pub async fn chat_stop(state: State<'_, AppState>, stream_id: String) -> Result<bool, CommandError> {
    let handle = state.streams.lock().unwrap_or_else(|p| p.into_inner()).remove(&stream_id);
    match handle {
        Some(h) => {
            h.task.abort();
            h.sink.emit(ChatEvent::Status(RunState::Stopped));
            Ok(true)
        }
        None => Ok(false),
    }
}
