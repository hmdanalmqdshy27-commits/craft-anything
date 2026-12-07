//! Google Antigravity CLI, driven only through its documented ACP v1 interface.
//!
//! Authentication stays inside `agy`. Craft does not inspect credential files, send API keys,
//! use the legacy `agy -p` runner, or pass permission-bypass flags.

use super::*;
use std::path::Path;

/// Antigravity is ACP-only. The legacy `agy -p` runner auto-approved builder tools and could not
/// route its approvals through Craft, so it must never be used as a fallback.
pub struct Antigravity;

impl AgentAdapter for Antigravity {
    fn ids(&self) -> &'static [&'static str] {
        &["antigravity", "agy"]
    }

    fn args(&self, _cx: &ArgsCx) -> Vec<String> {
        // ACP-only: the native runner refuses this adapter before asking for arguments.
        Vec::new()
    }

    fn requires_acp(&self) -> bool {
        true
    }

    fn plain_fallback(&self) -> bool {
        false
    }

    fn resumes(&self) -> bool {
        true
    }

    fn answers_questions(&self) -> bool {
        // The model catalogue opens a no-prompt metadata session through this capability.
        // Actual question runs are still refused by validate_access below.
        true
    }

    fn has_model_catalog(&self) -> bool {
        true
    }

    fn model_catalog_depends_on_selection(&self) -> bool {
        true
    }

    fn model_catalog(
        &self,
        config: &BackendConfig,
        options: &BackendOptions,
        directory: Option<&Path>,
        stop: &Stop,
    ) -> Result<Vec<models::AgentModel>, ToolError> {
        let metadata = super::super::acp_model_metadata(config, options, directory, stop)?;
        Ok(catalogue(&metadata, options))
    }

    fn validate_model(&self, config: &BackendConfig, options: &BackendOptions, directory: Option<&Path>, stop: &Stop) -> Result<(), ToolError> {
        stop.check()?;
        self.validate_options(options)?;
        if options.cli_model.is_none() && options.cli_thinking.is_none() {
            return Ok(());
        }
        models::validate(options, &self.model_catalog(config, options, directory, stop)?)
    }

    fn model_in_use(&self, options: Option<&BackendOptions>) -> Option<String> {
        Some(
            options
                .and_then(|options| options.cli_model.as_deref().map(str::trim).filter(|model| !model.is_empty()).map(str::to_string))
                .unwrap_or_else(|| "Antigravity default".into()),
        )
    }

    fn model_choices(&self, config: &BackendConfig, options: &BackendOptions) -> Result<Vec<String>, ToolError> {
        Ok(self.model_catalog(config, options, None, &Stop::default())?.into_iter().map(|model| model.id).collect())
    }

    fn supports_model_tuning(&self) -> bool {
        // Model-specific thinking levels are exposed in AgentModel; no context-window tiers are
        // advertised here, so do not show the unrelated Copilot context picker.
        false
    }

    fn check_tool_server(&self, stop: &CancelToken) -> Result<(), ToolError> {
        cli_can_start(craft_anything_platform::self_cli_path().as_deref(), stop)
    }

    fn process(&self, program: &str) -> craft_anything_platform::process::Process {
        // Antigravity can use a Gemini API key, Google Cloud ADC, or a custom Gemini endpoint.
        // Remove their documented environment switches only from this child process. We do not
        // inspect their values or any credential files; the CLI must use its account login.
        without_non_individual_auth_env(craft_anything_platform::process::Process::new(program))
    }

    fn acp_options(&self, _options: &BackendOptions, _access: Access) -> Vec<String> {
        // Never pass flags that change the CLI's approval policy or introduce another transport.
        Vec::new()
    }

    fn validate_options(&self, options: &BackendOptions) -> Result<(), ToolError> {
        if options.args.is_empty() {
            Ok(())
        } else {
            Err(ToolError::invalid("Extra Antigravity arguments are not supported through Craft's ACP integration.")
                .with_remediation("Remove the extra arguments. In particular, do not pass --dangerously-skip-permissions; keep approval settings in Antigravity and review them before each build."))
        }
    }

    fn validate_access(&self, access: Access) -> Result<(), ToolError> {
        match access {
            Access::Build => Ok(()),
            Access::Analyse | Access::CleanRoomAnalyse | Access::CleanRoomBuild | Access::Question | Access::CleanRoomQuestion => {
                Err(ToolError::invalid("Antigravity is supported only for Deep Build; analysis, questions, and Clean room access have not been established.")
                    .with_remediation("Use Deep Build only. Keep Antigravity in its default mode with toolPermission set to request-review, and remove broad allow rules for writes, commands, web, and MCP tools."))
            }
        }
    }

    fn acp_session_config(&self, options: &BackendOptions) -> Vec<(String, String)> {
        let mut config = Vec::new();
        if let Some(model) = options.cli_model.as_deref().map(str::trim).filter(|model| !model.is_empty()) {
            config.push(("model".into(), model.to_string()));
        }
        if let Some(thinking) = options.cli_thinking {
            // Antigravity calls this level "Extra"; Craft's shared Effort vocabulary stores it
            // as Xhigh. Translate only at the ACP boundary.
            let value = if thinking == crate::Effort::Xhigh { "extra" } else { thinking.as_str() };
            config.push(("thinking_level".into(), value.to_string()));
        }
        config
    }

    fn sign_in_fix(&self) -> Option<String> {
        Some(
            "Sign in to Antigravity with a personal Google Account by running `agy` interactively, or run `agy acp --login` in a terminal. Credentials remain inside Antigravity CLI; Craft does not read them or require an API key.".into(),
        )
    }
}

/// Remove environment switches that select Gemini API-key, ADC or custom-endpoint billing.
fn without_non_individual_auth_env(mut process: craft_anything_platform::process::Process) -> craft_anything_platform::process::Process {
    for name in [
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "GOOGLE_GEMINI_BASE_URL",
        "AGY_ADC_AUTH",
        "GOOGLE_CLOUD_PROJECT",
        "GOOGLE_CLOUD_QUOTA_PROJECT",
        "GOOGLE_CLOUD_LOCATION",
        "GOOGLE_GENAI_USE_VERTEXAI",
        "GOOGLE_GENAI_USE_ENTERPRISE",
    ] {
        process = process.env_remove(name);
    }
    process
}

/// Use only models and thinking values advertised by the active Antigravity ACP session.
/// Some ACP clients expose model choices in both `models.availableModels` and the `model`
/// config option, so accept either without introducing a local model list.
fn catalogue(metadata: &super::super::acp::ModelMetadata, options: &BackendOptions) -> Vec<models::AgentModel> {
    let tuning = crate::model_options::ModelTuning::from_metadata(metadata.current_model.clone(), &metadata.config_options);
    let active = options.cli_model.as_deref().map(str::trim).filter(|model| !model.is_empty()).unwrap_or(metadata.current_model.as_str());
    let thinking: Vec<_> = tuning.reasoning.iter().filter_map(|choice| crate::Effort::parse(choice.value.as_str())).collect();

    let mut ids = metadata.models.clone();
    for option in &metadata.config_options {
        if option.get("id").and_then(serde_json::Value::as_str) != Some("model") {
            continue;
        }
        if let Some(choices) = option.get("options").and_then(serde_json::Value::as_array) {
            for choice in choices {
                if let Some(id) = choice.get("value").and_then(serde_json::Value::as_str).filter(|id| !id.trim().is_empty()) {
                    if !ids.iter().any(|existing| existing == id) {
                        ids.push(id.to_string());
                    }
                }
            }
        }
    }
    if !metadata.current_model.is_empty() && !ids.contains(&metadata.current_model) {
        ids.push(metadata.current_model.clone());
    }

    let mut seen = Vec::new();
    ids.retain(|id| !id.is_empty() && if seen.contains(id) { false } else { seen.push(id.clone()); true });
    ids.into_iter()
        .map(|id| models::AgentModel { name: id.clone(), thinking: if id == active { thinking.clone() } else { Vec::new() }, id })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BackendOptions;

    fn mcp() -> McpCommand {
        McpCommand { command: "craft-anything-cli".into(), args: vec!["mcp".into()], notes: None }
    }

    #[test]
    fn antigravity_is_acp_only_and_rejects_permission_or_transport_flags() {
        let options = BackendOptions::default();
        let mcp = mcp();
        let context = ArgsCx {
            options: &options,
            prompt: "build",
            preamble: "",
            mcp: &mcp,
            resume: None,
            builder: true,
            reads_checked: false,
            question: false,
            message_file: None,
            run_dir: None,
        };
        assert!(Antigravity.requires_acp());
        assert!(!Antigravity.plain_fallback());
        assert!(Antigravity.args(&context).is_empty());
        assert!(Antigravity.resumes());
        assert!(Antigravity.validate_access(Access::Build).is_ok());
        for access in [Access::Analyse, Access::CleanRoomAnalyse, Access::CleanRoomBuild, Access::Question, Access::CleanRoomQuestion] {
            assert!(Antigravity.validate_access(access).is_err(), "{access:?}");
        }

        for forbidden in ["--dangerously-skip-permissions", "--ide-mcp-port", "--sandbox"] {
            let options = BackendOptions { args: vec![forbidden.into()], ..Default::default() };
            let error = Antigravity.validate_options(&options).unwrap_err();
            assert!(error.message.contains("Extra Antigravity arguments"));
        }
        assert!(Antigravity.acp_options(&options, Access::Build).is_empty());
    }

    #[test]
    fn antigravity_model_catalogue_uses_only_server_advertised_options() {
        let metadata = super::super::super::acp::ModelMetadata {
            models: vec!["server-model-a".into()],
            current_model: "server-model-a".into(),
            config_options: vec![
                serde_json::json!({
                    "id": "model",
                    "options": [
                        {"value": "server-model-a", "name": "Model A"},
                        {"value": "server-model-b", "name": "Model B"}
                    ]
                }),
                serde_json::json!({
                    "id": "thinking_level",
                    "category": "thought_level",
                    "options": [
                        {"value": "low", "name": "Low"},
                        {"value": "extra", "name": "Extra"}
                    ]
                }),
            ],
        };
        let catalog = catalogue(&metadata, &BackendOptions::default());
        assert_eq!(catalog.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(), ["server-model-a", "server-model-b"]);
        assert_eq!(catalog[0].thinking, [crate::Effort::Low, crate::Effort::Xhigh]);
        assert!(catalog[1].thinking.is_empty(), "thinking is model-specific and only the current model's options are known");
    }

    #[test]
    fn antigravity_sends_the_dynamic_model_and_extra_thinking_value_to_acp() {
        let options = BackendOptions {
            cli_model: Some("model-returned-by-server".into()),
            cli_thinking: Some(crate::Effort::Xhigh),
            ..Default::default()
        };
        assert_eq!(
            Antigravity.acp_session_config(&options),
            [
                ("model".into(), "model-returned-by-server".into()),
                ("thinking_level".into(), "extra".into())
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_child_does_not_inherit_api_key_adc_or_custom_endpoint_switches() {
        use craft_anything_platform::process::Process;
        let mut process = Process::new("sh");
        let names = [
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_GEMINI_BASE_URL",
            "AGY_ADC_AUTH",
            "GOOGLE_CLOUD_PROJECT",
            "GOOGLE_CLOUD_QUOTA_PROJECT",
            "GOOGLE_CLOUD_LOCATION",
            "GOOGLE_GENAI_USE_VERTEXAI",
            "GOOGLE_GENAI_USE_ENTERPRISE",
        ];
        for name in names {
            process = process.env(name, "must-not-reach-antigravity");
        }
        let script = names.iter().map(|name| format!("! printenv {name} >/dev/null")).collect::<Vec<_>>().join(" && ");
        let output = without_non_individual_auth_env(process).args(["-c", script.as_str()]).run().unwrap();
        assert!(output.success, "Antigravity child inherited a non-Individual auth switch");
    }

    #[test]
    fn sign_in_guidance_uses_the_cli_and_does_not_request_credentials() {
        let message = Antigravity.sign_in_fix().unwrap();
        assert!(message.contains("agy acp --login"));
        assert!(message.contains("personal Google Account"));
        assert!(message.contains("does not read them"));
        assert!(!message.contains("API key"));
    }
}
