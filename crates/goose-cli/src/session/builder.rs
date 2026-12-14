use crate::cli::StreamableHttpOptions;

use super::output;
use super::{
    derive_extension_name_from_command, session_provider, split_extension_name_prefix, CliSession,
};
use console::style;
use goose::agents::{ExtensionError, StateMachineServices, StateMachineServicesConfig};
use goose::config::extensions::name_to_key;
use goose::config::resolve_extensions_for_new_session;
use goose::config::{Config, ExtensionConfig, GooseMode};
use goose::recipe::{Recipe, Response};
use goose::session::session_manager::SessionType;
use goose::session::{EnabledExtensionsState, SessionManager};
use rustyline::EditMode;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process;
use std::sync::Arc;
use tokio_util::task::AbortOnDropHandle;

fn disambiguate_stdio_extension_names(
    extensions: &mut [(String, ExtensionConfig)],
    renameable: &HashSet<usize>,
) -> Result<(), ExtensionError> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    // Only entries the caller marked fixed (explicitly named, or not a CLI
    // stdio extension at all) can make this an error — a fixed name colliding
    // with a renameable one is exactly the case the loop below resolves by
    // renaming the renameable side, not a real conflict.
    let mut fixed_counts: HashMap<String, usize> = HashMap::new();
    for (idx, (_, config)) in extensions.iter().enumerate() {
        let key = config.key();
        *counts.entry(key.clone()).or_default() += 1;
        if !renameable.contains(&idx) {
            *fixed_counts.entry(key).or_default() += 1;
        }
    }

    let duplicate_fixed_names = extensions.iter().enumerate().find(|(index, (_, config))| {
        !renameable.contains(index) && fixed_counts.get(&config.key()).copied().unwrap_or(0) > 1
    });
    if let Some((_, (_, config))) = duplicate_fixed_names {
        return Err(ExtensionError::ConfigError(format!(
            "extension name '{}' is already in use",
            config.name()
        )));
    }

    let mut taken: HashSet<String> = counts.keys().cloned().collect();
    for (idx, (_, config)) in extensions.iter_mut().enumerate() {
        if !renameable.contains(&idx) || counts.get(&config.key()).copied().unwrap_or(0) < 2 {
            continue;
        }
        let ExtensionConfig::External(oi_kit_agent::extension::ExtensionConfig::Stdio {
            name,
            cmd,
            args,
            ..
        }) = config
        else {
            continue;
        };
        let derived = derive_extension_name_from_command(cmd, args);
        let mut candidate = derived.clone();
        let mut suffix = 2;
        while candidate.is_empty() || taken.contains(&name_to_key(&candidate)) {
            candidate = format!("{}_{}", derived, suffix);
            suffix += 1;
        }
        taken.insert(name_to_key(&candidate));
        *name = candidate;
    }
    Ok(())
}

fn is_builtin_or_platform_extension(config: &ExtensionConfig) -> bool {
    matches!(
        config,
        ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. }
    )
}

fn deduplicate_cli_builtins(
    existing: &[(String, ExtensionConfig)],
    cli_extensions: &mut Vec<(String, ExtensionConfig, bool)>,
) {
    let mut seen_builtin_names = existing
        .iter()
        .filter(|(_, config)| is_builtin_or_platform_extension(config))
        .map(|(_, config)| config.key())
        .collect::<HashSet<_>>();

    cli_extensions.retain(|(_, config, _)| {
        !is_builtin_or_platform_extension(config) || seen_builtin_names.insert(config.key())
    });
}

fn parse_cli_flag_extensions(
    extensions: &[String],
    streamable_http_extensions: &[StreamableHttpOptions],
    builtins: &[String],
) -> Vec<(String, ExtensionConfig, bool)> {
    let mut extensions_to_load = Vec::new();

    for (idx, ext_str) in extensions.iter().enumerate() {
        match CliSession::parse_stdio_extension(ext_str) {
            Ok(config) => {
                let label = format!("stdio #{}", idx + 1);
                let explicitly_named = split_extension_name_prefix(ext_str).0.is_some();
                extensions_to_load.push((label, config, !explicitly_named));
            }
            Err(_) => {
                eprintln!(
                    "{}",
                    style("Warning: An invalid --extension value was ignored").yellow()
                );
            }
        }
    }

    for (idx, opts) in streamable_http_extensions.iter().enumerate() {
        let config = CliSession::parse_streamable_http_extension(&opts.url, opts.timeout);
        let label = format!("http #{}", idx + 1);
        extensions_to_load.push((label, config, false));
    }

    for builtin_str in builtins {
        let configs = CliSession::parse_builtin_extensions(builtin_str);
        for config in configs {
            extensions_to_load.push((config.name(), config, false));
        }
    }

    extensions_to_load
}

/// Configuration for building a new Goose session
///
/// This struct contains all the parameters needed to create a new session,
/// including session identification, extension configuration, and debug settings.
#[derive(Clone, Debug)]
pub struct SessionBuilderConfig {
    /// Session id, optional need to deduce from context
    pub session_id: Option<String>,
    /// Whether to resume an existing session
    pub resume: bool,
    /// Whether to fork an existing session (creates a copy of the original/existing session then resumes the copy)
    pub fork: bool,
    /// Whether to run without a session file
    pub no_session: bool,
    /// List of stdio extension commands to add
    pub extensions: Vec<String>,
    /// List of streamable HTTP extension commands to add
    pub streamable_http_extensions: Vec<StreamableHttpOptions>,
    /// List of builtin extension commands to add
    pub builtins: Vec<String>,
    pub no_profile: bool,
    /// Recipe for the session
    pub recipe: Option<Recipe>,
    /// Any additional system prompt to append to the default
    pub additional_system_prompt: Option<String>,
    /// Provider override from CLI arguments
    pub provider: Option<String>,
    /// Model override from CLI arguments
    pub model: Option<String>,
    /// Enable debug printing
    pub debug: bool,
    /// Maximum number of consecutive identical tool calls allowed
    pub max_tool_repetitions: Option<u32>,
    /// Maximum number of turns (iterations) allowed without user input
    pub max_turns: Option<u32>,
    /// ID of the scheduled job that triggered this session (if any)
    pub scheduled_job_id: Option<String>,
    /// Whether this session will be used interactively (affects debugging prompts)
    pub interactive: bool,
    /// Quiet mode - suppress non-response output
    pub quiet: bool,
    /// Output format (text, json)
    pub output_format: String,
    /// Print generation statistics after headless runs.
    pub stats: bool,
}

/// Manual implementation of Default to ensure proper initialization of output_format
/// This struct requires explicit default value for output_format field
impl Default for SessionBuilderConfig {
    fn default() -> Self {
        SessionBuilderConfig {
            session_id: None,
            resume: false,
            fork: false,
            no_session: false,
            extensions: Vec::new(),
            streamable_http_extensions: Vec::new(),
            builtins: Vec::new(),
            no_profile: false,
            recipe: None,
            additional_system_prompt: None,
            provider: None,
            model: None,
            debug: false,
            max_tool_repetitions: None,
            max_turns: None,
            scheduled_job_id: None,
            interactive: false,
            quiet: false,
            output_format: "text".to_string(),
            stats: false,
        }
    }
}

pub struct ExtensionFailure {
    pub label: String,
    pub error: anyhow::Error,
}

async fn load_extensions(
    services: Arc<StateMachineServices>,
    session_id: &str,
) -> anyhow::Result<Vec<ExtensionFailure>> {
    Ok(services
        .current_tools(session_id)
        .await?
        .start()
        .await
        .into_iter()
        .filter_map(|r| {
            r.error.map(|error| ExtensionFailure {
                label: r.name,
                error: anyhow::anyhow!(error),
            })
        })
        .collect())
}

struct ResolvedProviderConfig {
    provider_name: String,
    model_name: String,
    model_config: oi_kit_providers::model::ModelConfig,
}

fn validate_provider_override_context(
    session_config: &SessionBuilderConfig,
    saved_provider: Option<&str>,
    saved_model: Option<&str>,
    provider_name: &str,
    model_name: &str,
    provider_manages_own_context: bool,
) -> anyhow::Result<()> {
    let provider_changed = saved_provider
        .map(|saved| saved != provider_name)
        .unwrap_or_else(|| session_config.provider.is_some());
    let model_changed = saved_model
        .map(|saved| saved != model_name)
        .unwrap_or_else(|| session_config.model.is_some());

    if session_config.resume && provider_manages_own_context && (provider_changed || model_changed)
    {
        anyhow::bail!(
            "Cannot resume with provider or model changes because provider '{}' manages its own conversation context. Start a new session to use this provider or model.",
            provider_name
        );
    }

    Ok(())
}

async fn resolve_provider_and_model(
    session_config: &SessionBuilderConfig,
    config: &Config,
    saved_provider: Option<String>,
    saved_model_config: Option<oi_kit_providers::model::ModelConfig>,
) -> anyhow::Result<ResolvedProviderConfig> {
    let recipe_settings = session_config
        .recipe
        .as_ref()
        .and_then(|r| r.settings.as_ref());
    let runtime_provider: Option<String> =
        config.get_optional_runtime_or_env_param("GOOSE_PROVIDER")?;
    let persisted_provider: Option<String> =
        config.get_optional_persisted_param("active_provider")?;
    let configured_provider = runtime_provider.or(persisted_provider);
    let runtime_model: Option<String> = config.get_optional_runtime_or_env_param("GOOSE_MODEL")?;
    let configured_active_model = match configured_provider.as_deref() {
        Some(provider) => goose::config::get_provider_entry(config, provider)?
            .map(|entry| entry.model)
            .filter(|model| !model.is_empty()),
        None => None,
    };

    let provider_name = session_config
        .provider
        .clone()
        .or_else(|| saved_provider.clone())
        .or_else(|| recipe_settings.and_then(|s| s.goose_provider.clone()))
        .or_else(|| configured_provider.clone())
        .ok_or_else(|| anyhow::anyhow!("No provider configured. Run 'goose configure' first."))?;

    let saved_provider_matches = saved_provider.as_deref() == Some(provider_name.as_str());
    let provider_overridden = session_config.provider.is_some();
    let matching_recipe_model = recipe_settings.and_then(|settings| {
        let recipe_provider_matches = settings
            .goose_provider
            .as_deref()
            .is_none_or(|provider| provider == provider_name);

        if provider_overridden && recipe_provider_matches {
            settings.goose_model.clone()
        } else {
            None
        }
    });
    let matching_environment_model =
        if provider_overridden && configured_provider.as_deref() == Some(provider_name.as_str()) {
            runtime_model.clone()
        } else {
            None
        };
    let matching_config_model =
        if provider_overridden && configured_provider.as_deref() == Some(provider_name.as_str()) {
            configured_active_model.clone()
        } else {
            None
        };
    let configured_provider_model = if session_config.provider.is_some() {
        goose::config::get_provider_entry(config, &provider_name)?
            .map(|entry| entry.model)
            .filter(|model| !model.is_empty())
    } else {
        None
    };
    let target_provider_default = if provider_overridden
        && session_config.model.is_none()
        && matching_recipe_model.is_none()
        && matching_environment_model.is_none()
        && matching_config_model.is_none()
        && configured_provider_model.is_none()
    {
        Some(
            goose::providers::get_from_registry(&provider_name)
                .await
                .map_err(|_| anyhow::anyhow!("Selected provider is unavailable"))?
                .metadata()
                .default_model
                .clone(),
        )
        .filter(|model| !model.is_empty())
    } else {
        None
    };

    let model_name = session_config
        .model
        .clone()
        .or_else(|| {
            if session_config.resume {
                matching_environment_model.clone()
            } else {
                None
            }
        })
        .or_else(|| {
            if saved_provider_matches {
                saved_model_config.as_ref().map(|mc| mc.model_name.clone())
            } else {
                None
            }
        })
        .or(matching_recipe_model)
        .or(matching_environment_model)
        .or(matching_config_model)
        .or(configured_provider_model)
        .or(target_provider_default)
        .or_else(|| {
            if provider_overridden {
                None
            } else {
                recipe_settings.and_then(|s| s.goose_model.clone())
            }
        })
        .or_else(|| {
            if provider_overridden {
                None
            } else {
                runtime_model
                    .clone()
                    .or_else(|| configured_active_model.clone())
            }
        })
        .ok_or_else(|| anyhow::anyhow!("No model configured. Run 'goose configure' first."))?;

    let mut model_config = if session_config.resume
        && saved_provider_matches
        && saved_model_config
            .as_ref()
            .is_some_and(|mc| mc.model_name == model_name)
    {
        let mut config = saved_model_config.unwrap();
        config.normalize_effort_suffix();
        config = goose::model_config::with_rederived_cache_ttl(config)
            .map_err(|_| anyhow::anyhow!("Invalid cache TTL configuration"))?;
        if let Some(temp) = recipe_settings.and_then(|s| s.temperature) {
            config = config.with_temperature(Some(temp));
        }
        config
    } else {
        let mut config =
            goose::model_config::model_config_from_user_config(&provider_name, &model_name)
                .map_err(|_| anyhow::anyhow!("Failed to create model configuration"))?;
        if let Some(temp) = recipe_settings.and_then(|s| s.temperature) {
            config = config.with_temperature(Some(temp));
        }
        config
    };

    if !session_config.interactive {
        model_config = model_config.with_cache_ttl_clamped();
    }

    Ok(ResolvedProviderConfig {
        provider_name,
        model_name,
        model_config,
    })
}

async fn resolve_session_id(
    session_config: &SessionBuilderConfig,
    session_manager: &SessionManager,
    goose_mode: GooseMode,
) -> String {
    if session_config.no_session {
        let working_dir = std::env::current_dir().unwrap_or_else(|_| {
            output::render_error("Could not get working directory");
            process::exit(1);
        });
        let session = session_manager
            .create_session(
                working_dir,
                "CLI Session".to_string(),
                SessionType::Hidden,
                goose_mode,
            )
            .await
            .unwrap_or_else(|_| {
                output::render_error("Could not create session");
                process::exit(1);
            });
        session.id
    } else if session_config.resume {
        if let Some(ref session_id) = session_config.session_id {
            match session_manager.get_session(session_id, false).await {
                Ok(_) => session_id.clone(),
                Err(_) => {
                    output::render_error("Cannot resume session because it does not exist");
                    process::exit(1);
                }
            }
        } else {
            match session_manager
                .list_sessions_by_types(&[SessionType::User])
                .await
            {
                Ok(sessions) if !sessions.is_empty() => sessions[0].id.clone(),
                _ => {
                    output::render_error("Cannot resume - no previous sessions found");
                    process::exit(1);
                }
            }
        }
    } else {
        session_config.session_id.clone().unwrap()
    }
}

async fn handle_resumed_session_workdir(
    services: &StateMachineServices,
    session_id: &str,
    interactive: bool,
) {
    let session = services
        .session_manager
        .get_session(session_id, false)
        .await
        .unwrap_or_else(|_| {
            output::render_error("Failed to read session metadata");
            process::exit(1);
        });

    let current_workdir = std::env::current_dir().unwrap_or_else(|_| {
        output::render_error("Failed to get current working directory");
        process::exit(1);
    });
    if current_workdir == session.working_dir {
        return;
    }

    if interactive {
        let original_workdir =
            output::sanitize_terminal_line(&session.working_dir.display().to_string())
                .replace(['\n', '\t'], " ");
        let current_workdir_display =
            output::sanitize_terminal_line(&current_workdir.display().to_string())
                .replace(['\n', '\t'], " ");
        let change_workdir = cliclack::confirm(format!(
            "{} The original working directory of this session was set to {}. \
             Your current directory is {}. \
             Do you want to switch back to the original working directory?",
            style("WARNING:").yellow(),
            style(original_workdir).cyan(),
            style(current_workdir_display).cyan(),
        ))
        .initial_value(true)
        .interact()
        .unwrap_or_else(|_| {
            output::render_error("Failed to get user input");
            process::exit(1);
        });

        if change_workdir {
            if !session.working_dir.exists() {
                output::render_error(
                    "Cannot switch because the original working directory no longer exists",
                );
            } else if std::env::set_current_dir(&session.working_dir).is_err() {
                output::render_error("Failed to switch to original working directory");
            }
        }
    } else {
        eprintln!(
            "{}",
            style(
                "Warning: Working directory differs from the session; staying in the current directory."
            )
            .yellow()
        );
    }
}

async fn collect_extension_configs(
    services: &StateMachineServices,
    session_config: &SessionBuilderConfig,
    recipe: Option<&Recipe>,
    session_id: &str,
) -> Result<Vec<ExtensionConfig>, ExtensionError> {
    let recipe_extensions = recipe.and_then(|r| r.extensions.as_deref());
    let configured_extensions: Vec<ExtensionConfig> = if session_config.resume {
        EnabledExtensionsState::for_session(&services.session_manager, session_id, Config::global())
            .await
            .map_err(|_| ExtensionError::ConfigError("Extension configuration is invalid".into()))?
    } else if session_config.no_profile {
        Vec::new()
    } else {
        resolve_extensions_for_new_session(recipe_extensions, None)
            .map_err(|_| ExtensionError::ConfigError("Extension configuration is invalid".into()))?
    };

    let mut cli_flag_extensions = parse_cli_flag_extensions(
        &session_config.extensions,
        &session_config.streamable_http_extensions,
        &session_config.builtins,
    );

    let mut all: Vec<(String, ExtensionConfig)> = configured_extensions
        .into_iter()
        .map(|config| (config.name(), config))
        .collect();
    if !session_config.no_profile && !session_config.resume && recipe_extensions.is_none() {
        let project_root = std::env::current_dir().ok();
        let plugin_extensions = goose::plugins::mcp_servers::enabled_plugin_mcp_servers(
            Config::global(),
            project_root.as_deref(),
        )
        .map_err(|_| ExtensionError::ConfigError("Plugin MCP configuration is invalid".into()))?;
        all.extend(
            plugin_extensions
                .into_iter()
                .map(|config| (config.name(), config)),
        );
    }

    deduplicate_cli_builtins(&all, &mut cli_flag_extensions);

    let cli_start = all.len();
    let renameable = cli_flag_extensions
        .iter()
        .enumerate()
        .filter_map(|(index, (_, _, renameable))| renameable.then_some(cli_start + index))
        .collect();
    all.extend(
        cli_flag_extensions
            .into_iter()
            .map(|(label, config, _)| (label, config)),
    );
    disambiguate_stdio_extension_names(&mut all, &renameable)?;

    Ok(all.into_iter().map(|(_, config)| config).collect())
}

async fn configure_session_prompts(
    session_manager: &SessionManager,
    session_id: &str,
    config: &Config,
    session_config: &SessionBuilderConfig,
) -> anyhow::Result<()> {
    if let Some(ref additional_prompt) = session_config.additional_system_prompt {
        goose::agents::prompt_manager::validate_system_prompt_override(additional_prompt)?;
        session_manager
            .set_system_prompt_extra(session_id, "additional", Some(additional_prompt.clone()))
            .await?;
    }

    let system_prompt_file: Option<String> =
        config.get_optional_param("GOOSE_SYSTEM_PROMPT_FILE_PATH")?;
    if let Some(ref path) = system_prompt_file {
        let override_prompt =
            goose::agents::prompt_manager::read_system_prompt_override(Path::new(path))?;
        session_manager
            .update(session_id)
            .system_prompt_override(Some(override_prompt))
            .apply()
            .await?;
    }
    Ok(())
}

pub async fn build_session(session_config: SessionBuilderConfig) -> CliSession {
    match try_build_session(session_config).await {
        Ok(session) => session,
        Err(_) => {
            output::render_error(
                "Session initialization failed.\n\
                Please check your system keychain and run 'goose configure' again.\n\
                If your system is unable to use the keyring, please try setting secret key(s) via environment variables.\n\
                For more info, see: https://goose-docs.ai/docs/troubleshooting/#keychainkeyring-errors",
            );
            process::exit(1);
        }
    }
}

pub async fn try_build_session(session_config: SessionBuilderConfig) -> anyhow::Result<CliSession> {
    let config = Config::global();
    let goose_mode = config
        .resolve_goose_mode()
        .map_err(|_| anyhow::anyhow!("Goose mode configuration is invalid"))?;
    let services = if session_config.resume {
        StateMachineServices::for_cli_resume()?
    } else {
        StateMachineServices::with_config(StateMachineServicesConfig::cli()?)
    };

    let session_manager = services.session_manager.clone();

    let (saved_provider, saved_model_config) = if session_config.resume {
        if let Some(ref session_id) = session_config.session_id {
            match session_manager.get_session(session_id, false).await {
                Ok(session_data) => (session_data.provider_name, session_data.model_config),
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let saved_provider_for_validation = saved_provider.clone();
    let saved_model_for_validation = saved_model_config
        .as_ref()
        .map(|model_config| model_config.model_name.clone());
    let resolved =
        resolve_provider_and_model(&session_config, config, saved_provider, saved_model_config)
            .await?;

    let recipe = session_config.recipe.as_ref();

    if recipe
        .and_then(|r| r.response.as_ref())
        .map(Response::validate)
        .is_some_and(|result| result.is_err())
    {
        output::render_error("Invalid recipe response");
        process::exit(1);
    }

    let session_id = resolve_session_id(&session_config, &session_manager, goose_mode).await;

    if session_config.resume {
        handle_resumed_session_workdir(&services, &session_id, session_config.interactive).await;
    }

    let selected_extensions =
        match collect_extension_configs(&services, &session_config, recipe, &session_id).await {
            Ok(exts) => exts,
            Err(_) => {
                output::render_error("Failed to collect extensions");
                process::exit(1);
            }
        };
    for extension in selected_extensions
        .iter()
        .filter(|extension| services.is_extension_disabled(extension))
    {
        let name = output::sanitize_terminal_line(&extension.name()).replace(['\n', '\t'], " ");
        eprintln!(
            "{}",
            style(format!(
                "Skipping extension '{name}' on resume because it is disabled in the current configuration."
            ))
            .yellow()
        );
    }
    if services
        .session_manager
        .update_enabled_extensions(&session_id, |selected| *selected = selected_extensions)
        .await
        .is_err()
    {
        output::render_error("Failed to save session extensions");
        process::exit(1);
    }

    let new_provider = session_provider(&services, &session_id, &resolved.provider_name)
        .await
        .map_err(|_| anyhow::anyhow!("Session provider is unavailable"))?;
    let effective_provider_name = resolved.provider_name.clone();
    let effective_model_name = resolved.model_name.clone();
    let effective_model_config = resolved.model_config.clone();
    tracing::info!("Model selection resolved");

    validate_provider_override_context(
        &session_config,
        saved_provider_for_validation.as_deref(),
        saved_model_for_validation.as_deref(),
        &effective_provider_name,
        &effective_model_name,
        new_provider.manages_own_context(),
    )
    .unwrap_or_else(|_| {
        output::render_error("Provider override is incompatible with the saved session");
        process::exit(1);
    });

    services
        .switch_provider(
            &session_id,
            &effective_provider_name,
            effective_model_config,
        )
        .await
        .unwrap_or_else(|_| {
            output::render_error("Failed to initialize agent");
            process::exit(1);
        });

    services
        .update_goose_mode(goose_mode, &session_id)
        .await
        .unwrap_or_else(|_| {
            output::render_error("Failed to set session mode");
            process::exit(1);
        });

    if let Some(recipe) = session_config.recipe.clone() {
        if session_manager
            .update(&session_id)
            .recipe(Some(recipe))
            .apply()
            .await
            .is_err()
        {
            tracing::warn!("Failed to store recipe on session");
        }
    }

    // Extensions are loaded after session creation because we may change
    // directory when resuming.
    let agent_ptr = services;
    let loading_handle = AbortOnDropHandle::new(tokio::spawn({
        let services = agent_ptr.clone();
        let sid = session_id.clone();
        async move { load_extensions(services, &sid).await }
    }));

    let edit_mode = match config.get_optional_param::<String>("EDIT_MODE")? {
        Some(edit_mode) if edit_mode.eq_ignore_ascii_case("emacs") => Some(EditMode::Emacs),
        Some(edit_mode) if edit_mode.eq_ignore_ascii_case("vi") => Some(EditMode::Vi),
        Some(_) => anyhow::bail!("EDIT_MODE must be 'emacs' or 'vi'"),
        None => None,
    };

    let debug_mode =
        session_config.debug || config.get_optional_param("GOOSE_DEBUG")?.unwrap_or(false);

    configure_session_prompts(&session_manager, &session_id, config, &session_config)
        .await
        .unwrap_or_else(|_| {
            output::render_error("Failed to configure session prompts");
            process::exit(1);
        });

    let session = CliSession::new(
        agent_ptr,
        session_id.clone(),
        debug_mode,
        session_config.scheduled_job_id.clone(),
        session_config.max_turns,
        edit_mode,
        session_config.output_format.clone(),
        session_config.stats,
        session_config.interactive,
        Some(loading_handle),
    )
    .await;

    if !session_config.quiet {
        output::display_session_info(
            session_config.resume,
            &effective_provider_name,
            &effective_model_name,
            &Some(session_id),
        );
    }
    Ok(session)
}

pub fn is_provider_unavailable_error(e: &anyhow::Error) -> bool {
    let msg = e.to_string();
    msg.contains("is not set")
        || msg.contains("not configured")
        || msg.contains("Configuration value not found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use goose::config::{set_provider_entry, ProviderEntry};
    use goose::session::SessionManager;
    use tempfile::TempDir;

    fn stdio_names(extensions: &[&str]) -> Vec<String> {
        let parsed = parse_cli_flag_extensions(
            &extensions.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            &[],
            &[],
        );
        let renameable = parsed
            .iter()
            .enumerate()
            .filter_map(|(index, (_, _, renameable))| renameable.then_some(index))
            .collect();
        let mut configs: Vec<_> = parsed
            .into_iter()
            .map(|(label, config, _)| (label, config))
            .collect();
        disambiguate_stdio_extension_names(&mut configs, &renameable).unwrap();
        configs
            .into_iter()
            .map(|(_, config)| config.name())
            .collect()
    }

    #[test]
    fn test_colliding_launcher_names_fall_back_to_the_command_line() {
        assert_eq!(
            stdio_names(&[
                "npx -y @modelcontextprotocol/server-memory",
                "npx -y @modelcontextprotocol/server-filesystem",
            ]),
            vec!["server-memory".to_string(), "server-filesystem".to_string()]
        );
    }

    #[test]
    fn test_explicit_names_survive_a_collision() {
        assert_eq!(
            stdio_names(&["python -m word_mcp", "memory:python -m memory_mcp"]),
            vec!["python".to_string(), "memory".to_string()]
        );
        assert_eq!(
            stdio_names(&[
                "word:python -m word_mcp",
                "python -m a_mcp",
                "python -m b_mcp",
            ]),
            vec![
                "word".to_string(),
                "python_m_a_mcp".to_string(),
                "python_m_b_mcp".to_string(),
            ]
        );
    }

    #[test]
    fn test_normalized_names_are_disambiguated() {
        assert_eq!(
            stdio_names(&["MyTool --server a", "mytool --server b"]),
            vec!["mytool_server_a".to_string(), "mytool_server_b".to_string()]
        );
    }

    #[test]
    fn test_cli_name_is_disambiguated_against_configured_extension() {
        let mut extensions = vec![
            (
                "configured".to_string(),
                CliSession::parse_stdio_extension("npx configured-server").unwrap(),
            ),
            (
                "cli".to_string(),
                CliSession::parse_stdio_extension("npx cli-server").unwrap(),
            ),
        ];
        disambiguate_stdio_extension_names(&mut extensions, &HashSet::from([1])).unwrap();
        assert_eq!(extensions[0].1.name(), "npx");
        assert_eq!(extensions[1].1.name(), "npx_cli-server");
    }

    #[test]
    fn test_fixed_counted_per_key_not_globally() {
        // `duplicate_fixed_names` must count *fixed entries sharing a key*,
        // not "is there more than one fixed entry at all" -- otherwise a
        // fixed entry with a unique name, sitting alongside a fixed+renameable
        // collision on a different key, would wrongly trip the same error.
        let mut extensions = vec![
            (
                "configured a".to_string(),
                // Fixed, name "word" -- unique, no collision with anything.
                CliSession::parse_stdio_extension("word:npx server-a").unwrap(),
            ),
            (
                "configured b".to_string(),
                // Fixed, name "npx" -- collides with the renameable entry below.
                CliSession::parse_stdio_extension("npx server-b").unwrap(),
            ),
            (
                "cli".to_string(),
                // Renameable, also defaults to "npx".
                CliSession::parse_stdio_extension("npx cli-server").unwrap(),
            ),
        ];
        disambiguate_stdio_extension_names(&mut extensions, &HashSet::from([2])).unwrap();
        assert_eq!(extensions[0].1.name(), "word");
        assert_eq!(extensions[1].1.name(), "npx");
        assert_eq!(extensions[2].1.name(), "npx_cli-server");
    }

    #[test]
    fn test_duplicate_explicit_names_are_rejected() {
        let mut extensions = vec![
            (
                "first".to_string(),
                CliSession::parse_stdio_extension("memory:npx first").unwrap(),
            ),
            (
                "second".to_string(),
                CliSession::parse_stdio_extension("Memory:npx second").unwrap(),
            ),
        ];
        let error =
            disambiguate_stdio_extension_names(&mut extensions, &HashSet::new()).unwrap_err();
        assert!(error
            .to_string()
            .contains("extension name 'memory' is already in use"));
    }

    #[test]
    fn test_cli_builtin_reuses_configured_registered_extension() {
        let configured = CliSession::parse_builtin_extensions("developer")
            .into_iter()
            .next()
            .unwrap();
        let extensions = vec![("configured".to_string(), configured)];
        let mut cli = parse_cli_flag_extensions(&[], &[], &["developer".to_string()]);

        deduplicate_cli_builtins(&extensions, &mut cli);

        assert!(cli.is_empty());
    }

    #[test]
    fn test_cli_builtin_does_not_reuse_different_extension_with_same_name() {
        let extensions = vec![(
            "configured".to_string(),
            CliSession::parse_stdio_extension("developer:npx custom-developer").unwrap(),
        )];
        let mut cli = parse_cli_flag_extensions(&[], &[], &["developer".to_string()]);

        deduplicate_cli_builtins(&extensions, &mut cli);

        assert_eq!(cli.len(), 1);
    }

    #[test]
    fn test_identical_commands_still_get_distinct_names() {
        assert_eq!(
            stdio_names(&["python -m word_mcp", "python -m word_mcp"]),
            vec![
                "python_m_word_mcp".to_string(),
                "python_m_word_mcp_2".to_string()
            ]
        );
    }

    fn test_config(temp_dir: &TempDir) -> Config {
        Config::new_with_file_secrets(
            temp_dir.path().join("config.yaml"),
            temp_dir.path().join("secrets.yaml"),
        )
        .unwrap()
    }

    fn clear_provider_env() -> env_lock::EnvGuard<'static> {
        env_lock::lock_env([
            ("GOOSE_PROVIDER", None::<&str>),
            ("GOOSE_MODEL", None::<&str>),
        ])
    }

    fn saved_model_config(model_name: &str) -> oi_kit_providers::model::ModelConfig {
        oi_kit_providers::model::ModelConfig::new(model_name).with_merged_request_params(
            std::collections::HashMap::from([(
                "anthropic_beta".to_string(),
                serde_json::json!(["prompt-caching-2024-07-31"]),
            )]),
        )
    }

    #[test]
    fn test_session_builder_config_creation() {
        let config = SessionBuilderConfig {
            session_id: None,
            resume: false,
            fork: false,
            no_session: false,
            extensions: vec!["echo test".to_string()],
            streamable_http_extensions: vec![StreamableHttpOptions {
                url: "http://localhost:8080/mcp".to_string(),
                timeout: goose::config::DEFAULT_EXTENSION_TIMEOUT,
            }],
            builtins: vec!["developer".to_string()],
            no_profile: false,
            recipe: None,
            additional_system_prompt: Some("Test prompt".to_string()),
            provider: None,
            model: None,
            debug: true,
            max_tool_repetitions: Some(5),
            max_turns: None,
            scheduled_job_id: None,
            interactive: true,
            quiet: false,
            output_format: "text".to_string(),
            stats: false,
        };

        assert_eq!(config.extensions.len(), 1);
        assert_eq!(config.streamable_http_extensions.len(), 1);
        assert_eq!(config.builtins.len(), 1);
        assert!(config.debug);
        assert_eq!(config.max_tool_repetitions, Some(5));
        assert!(config.max_turns.is_none());
        assert!(config.scheduled_job_id.is_none());
        assert!(config.interactive);
        assert!(!config.quiet);
    }

    #[test]
    fn test_session_builder_config_default() {
        let config = SessionBuilderConfig::default();

        assert!(config.session_id.is_none());
        assert!(!config.resume);
        assert!(!config.no_session);
        assert!(config.extensions.is_empty());
        assert!(config.streamable_http_extensions.is_empty());
        assert!(config.builtins.is_empty());
        assert!(!config.no_profile);
        assert!(config.recipe.is_none());
        assert!(config.additional_system_prompt.is_none());
        assert!(!config.debug);
        assert!(config.max_tool_repetitions.is_none());
        assert!(config.max_turns.is_none());
        assert!(config.scheduled_job_id.is_none());
        assert!(!config.interactive);
        assert!(!config.quiet);
        assert!(!config.fork);
    }

    #[tokio::test]
    async fn resume_provider_override_uses_target_provider_model() {
        let _guard = clear_provider_env();
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        set_provider_entry(
            &config,
            "openai",
            &ProviderEntry {
                enabled: true,
                model: "gpt-5.4".to_string(),
                configured: true,
            },
        )
        .unwrap();

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                provider: Some("openai".to_string()),
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("anthropic".to_string()),
            Some(oi_kit_providers::model::ModelConfig::new(
                "claude-sonnet-4-6",
            )),
        )
        .await
        .unwrap();

        assert_eq!(resolved.provider_name, "openai");
        assert_eq!(resolved.model_name, "gpt-5.4");
        assert_eq!(resolved.model_config.model_name, "gpt-5.4");
    }

    #[tokio::test]
    async fn matching_provider_override_preserves_configured_model() {
        let _guard = clear_provider_env();
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        goose::config::set_active_provider(&config, "openai", "my-custom-model").unwrap();

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                provider: Some("openai".to_string()),
                ..SessionBuilderConfig::default()
            },
            &config,
            None,
            None,
        )
        .await
        .unwrap();

        assert_eq!(resolved.provider_name, "openai");
        assert_eq!(resolved.model_name, "my-custom-model");
        assert_eq!(resolved.model_config.model_name, "my-custom-model");
    }

    #[tokio::test]
    async fn matching_environment_model_overrides_saved_model() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", Some("openai")),
            ("GOOSE_MODEL", Some("environment-model")),
        ]);
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        set_provider_entry(
            &config,
            "openai",
            &ProviderEntry {
                enabled: true,
                model: "configured-model".to_string(),
                configured: true,
            },
        )
        .unwrap();

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                provider: Some("openai".to_string()),
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("openai".to_string()),
            Some(oi_kit_providers::model::ModelConfig::new("saved-model")),
        )
        .await
        .unwrap();

        assert_eq!(resolved.provider_name, "openai");
        assert_eq!(resolved.model_name, "environment-model");
        assert_eq!(resolved.model_config.model_name, "environment-model");
    }

    #[tokio::test]
    async fn matching_provider_override_preserves_saved_model_over_configured_model() {
        let _guard = clear_provider_env();
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        config.set_param("active_provider", "openai").unwrap();
        set_provider_entry(
            &config,
            "openai",
            &ProviderEntry {
                enabled: true,
                model: "configured-model".to_string(),
                configured: true,
            },
        )
        .unwrap();

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                provider: Some("openai".to_string()),
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("openai".to_string()),
            Some(oi_kit_providers::model::ModelConfig::new("saved-model")),
        )
        .await
        .unwrap();

        assert_eq!(resolved.provider_name, "openai");
        assert_eq!(resolved.model_name, "saved-model");
        assert_eq!(resolved.model_config.model_name, "saved-model");
    }

    #[tokio::test]
    async fn matching_provider_override_preserves_recipe_model() {
        let _guard = clear_provider_env();
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        goose::config::set_active_provider(&config, "openai", "configured-model").unwrap();
        let recipe = serde_json::from_value(serde_json::json!({
            "version": "1.0.0",
            "title": "test recipe",
            "description": "test recipe",
            "instructions": "test",
            "settings": {
                "goose_provider": "openai",
                "goose_model": "recipe-model"
            }
        }))
        .unwrap();

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                provider: Some("openai".to_string()),
                recipe: Some(recipe),
                ..SessionBuilderConfig::default()
            },
            &config,
            None,
            None,
        )
        .await
        .unwrap();

        assert_eq!(resolved.provider_name, "openai");
        assert_eq!(resolved.model_name, "recipe-model");
        assert_eq!(resolved.model_config.model_name, "recipe-model");
    }

    #[tokio::test]
    async fn conflicting_recipe_model_is_ignored_for_provider_override() {
        let _guard = clear_provider_env();
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        set_provider_entry(
            &config,
            "openai",
            &ProviderEntry {
                enabled: true,
                model: "openai-model".to_string(),
                configured: true,
            },
        )
        .unwrap();
        let recipe = serde_json::from_value(serde_json::json!({
            "version": "1.0.0",
            "title": "test recipe",
            "description": "test recipe",
            "instructions": "test",
            "settings": {
                "goose_provider": "anthropic",
                "goose_model": "claude-model"
            }
        }))
        .unwrap();

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                provider: Some("openai".to_string()),
                recipe: Some(recipe),
                ..SessionBuilderConfig::default()
            },
            &config,
            None,
            None,
        )
        .await
        .unwrap();

        assert_eq!(resolved.provider_name, "openai");
        assert_eq!(resolved.model_name, "openai-model");
    }

    #[tokio::test]
    async fn resume_provider_override_uses_target_provider_default_instead_of_active_model() {
        let _guard = clear_provider_env();
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        goose::config::set_active_provider(&config, "anthropic", "claude-sonnet-4-6").unwrap();
        let expected_model = goose::providers::get_from_registry("openai")
            .await
            .unwrap()
            .metadata()
            .default_model
            .clone();

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                provider: Some("openai".to_string()),
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("anthropic".to_string()),
            Some(oi_kit_providers::model::ModelConfig::new(
                "claude-sonnet-4-6",
            )),
        )
        .await
        .unwrap();

        assert_eq!(resolved.provider_name, "openai");
        assert_eq!(resolved.model_name, expected_model);
        assert_ne!(resolved.model_name, "claude-sonnet-4-6");
    }

    #[tokio::test]
    async fn resume_provider_override_rebuilds_same_named_model_config() {
        let _guard = clear_provider_env();
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        let saved_model_config = saved_model_config("current");

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                provider: Some("openai".to_string()),
                model: Some("current".to_string()),
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("anthropic".to_string()),
            Some(saved_model_config),
        )
        .await
        .unwrap();

        assert!(!resolved
            .model_config
            .request_params
            .as_ref()
            .is_some_and(|params| params.contains_key("anthropic_beta")));
    }

    #[tokio::test]
    async fn resume_same_provider_reuses_saved_model_config() {
        let _guard = clear_provider_env();
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        let saved_model_config = saved_model_config("current");

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("anthropic".to_string()),
            Some(saved_model_config),
        )
        .await
        .unwrap();

        assert!(resolved
            .model_config
            .request_params
            .as_ref()
            .is_some_and(|params| params.contains_key("anthropic_beta")));
    }

    #[tokio::test]
    async fn resume_rederives_cache_ttl_from_config_not_session() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", None::<&str>),
            ("GOOSE_MODEL", None::<&str>),
            ("GOOSE_CACHE_TTL", Some("1h")),
        ]);
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        let saved =
            oi_kit_providers::model::ModelConfig::new("claude-sonnet-4-6").with_cache_ttl("5m");

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                interactive: true,
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("anthropic".to_string()),
            Some(saved),
        )
        .await
        .unwrap();

        assert_eq!(resolved.model_config.cache_ttl().as_deref(), Some("1h"));
    }

    #[tokio::test]
    async fn resume_drops_saved_cache_ttl_when_config_absent() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", None::<&str>),
            ("GOOSE_MODEL", None::<&str>),
            ("GOOSE_CACHE_TTL", None::<&str>),
        ]);
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        let saved =
            oi_kit_providers::model::ModelConfig::new("claude-sonnet-4-6").with_cache_ttl("1h");

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                interactive: true,
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("anthropic".to_string()),
            Some(saved),
        )
        .await
        .unwrap();

        assert!(resolved.model_config.cache_ttl().is_none());
    }

    #[tokio::test]
    async fn headless_resume_clamps_rederived_cache_ttl() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", None::<&str>),
            ("GOOSE_MODEL", None::<&str>),
            ("GOOSE_CACHE_TTL", Some("1h")),
        ]);
        let temp_dir = TempDir::new().unwrap();
        let config = test_config(&temp_dir);
        let saved = oi_kit_providers::model::ModelConfig::new("claude-sonnet-4-6");

        let resolved = resolve_provider_and_model(
            &SessionBuilderConfig {
                resume: true,
                interactive: false,
                ..SessionBuilderConfig::default()
            },
            &config,
            Some("anthropic".to_string()),
            Some(saved),
        )
        .await
        .unwrap();

        assert_eq!(resolved.model_config.cache_ttl().as_deref(), Some("5m"));
    }

    #[test]
    fn resumed_provider_override_rejects_context_owning_provider() {
        let error = validate_provider_override_context(
            &SessionBuilderConfig {
                resume: true,
                provider: Some("claude-acp".to_string()),
                ..SessionBuilderConfig::default()
            },
            Some("openai"),
            Some("gpt-5.4"),
            "claude-acp",
            "claude-sonnet-4-6",
            true,
        )
        .expect_err("context-owning replacement provider should be rejected");

        assert_eq!(
            error.to_string(),
            "Cannot resume with provider or model changes because provider 'claude-acp' manages its own conversation context. Start a new session to use this provider or model."
        );
    }

    #[test]
    fn resumed_same_context_owning_provider_override_is_allowed() {
        let result = validate_provider_override_context(
            &SessionBuilderConfig {
                resume: true,
                provider: Some("claude-acp".to_string()),
                ..SessionBuilderConfig::default()
            },
            Some("claude-acp"),
            Some("current"),
            "claude-acp",
            "current",
            true,
        );

        assert!(result.is_ok());
    }

    #[test]
    fn resumed_context_owning_provider_rejects_model_change() {
        let result = validate_provider_override_context(
            &SessionBuilderConfig {
                resume: true,
                model: Some("new-model".to_string()),
                ..SessionBuilderConfig::default()
            },
            Some("claude-acp"),
            Some("current"),
            "claude-acp",
            "new-model",
            true,
        );

        assert!(result.is_err());
    }

    #[test]
    fn new_session_provider_override_allows_context_owning_provider() {
        let result = validate_provider_override_context(
            &SessionBuilderConfig {
                provider: Some("claude-acp".to_string()),
                ..SessionBuilderConfig::default()
            },
            None,
            None,
            "claude-acp",
            "current",
            true,
        );

        assert!(result.is_ok());
    }

    #[test]
    fn resumed_session_without_provider_override_allows_context_owning_provider() {
        let result = validate_provider_override_context(
            &SessionBuilderConfig {
                resume: true,
                ..SessionBuilderConfig::default()
            },
            Some("claude-acp"),
            Some("current"),
            "claude-acp",
            "current",
            true,
        );

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_implicit_resume_ignores_newer_scheduled_sessions() {
        let temp_dir = TempDir::new().unwrap();
        let session_manager = SessionManager::new(temp_dir.path().to_path_buf());
        let goose_mode = GooseMode::default();

        let user_session = session_manager
            .create_session(
                temp_dir.path().to_path_buf(),
                "User session".to_string(),
                SessionType::User,
                goose_mode,
            )
            .await
            .unwrap();
        session_manager
            .create_session(
                temp_dir.path().to_path_buf(),
                "Scheduled job: test".to_string(),
                SessionType::Scheduled,
                goose_mode,
            )
            .await
            .unwrap();

        let resolved = resolve_session_id(
            &SessionBuilderConfig {
                resume: true,
                ..SessionBuilderConfig::default()
            },
            &session_manager,
            goose_mode,
        )
        .await;

        assert_eq!(resolved, user_session.id);
    }
}
