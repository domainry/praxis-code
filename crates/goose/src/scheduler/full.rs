use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use chrono::{DateTime, Local, Utc};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio_cron_scheduler::{job::JobId, Job, JobScheduler as TokioJobScheduler};
use tokio_util::sync::CancellationToken;

use crate::agents::{AgentEvent, SessionConfig, StateMachineServices};
use crate::config::{resolve_extensions_for_new_session, Config, GooseMode};
use crate::conversation::message::Message;
use crate::conversation::Conversation;
use crate::model_config::resolve_provider_and_model_config;
use crate::providers::private_file::{
    read_private_text_file, remove_private_file, write_private_file,
};
use crate::recipe::build_recipe::build_recipe_from_template;
use crate::recipe::validate_recipe::{
    recipe_file_format, validate_recipe_for_scheduling, SchedulerRecipeError,
};
use crate::recipe::Recipe;
use crate::scheduler_trait::SchedulerTrait;
use crate::session::session_manager::SessionType;
use crate::session::{Session, SessionManager};

type RunningTasksMap = HashMap<String, CancellationToken>;
type JobsMap = HashMap<String, (JobId, ScheduledJob)>;

const MAX_SCHEDULE_PARAMETERS: usize = 32;
const MAX_SCHEDULE_PARAMETERS_BYTES: usize = 128 * 1024;
const MAX_SCHEDULE_JOBS: usize = 1024;

use super::*;

pub fn normalize_cron_expression(cron: &str) -> Result<String, SchedulerError> {
    let cron = cron.trim();
    let parts: Vec<&str> = cron.split_whitespace().collect();
    match parts.len() {
        5 => Ok(format!("0 {cron}")),
        6 => Ok(cron.to_string()),
        1 => match cron {
            "@yearly" | "@annually" => Ok("0 0 0 1 1 *".to_string()),
            "@monthly" => Ok("0 0 0 1 * *".to_string()),
            "@weekly" => Ok("0 0 0 * * 0".to_string()),
            "@daily" | "@midnight" => Ok("0 0 0 * * *".to_string()),
            "@hourly" => Ok("0 0 * * * *".to_string()),
            _ => Err(SchedulerError::CronParseError(format!(
                "Invalid cron expression '{cron}'"
            ))),
        },
        count => Err(SchedulerError::CronParseError(format!(
            "Invalid cron expression '{cron}': expected 5 or 6 fields, got {count}"
        ))),
    }
}

fn scheduled_recipes_dir(storage_path: &Path) -> PathBuf {
    storage_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("scheduled_recipes")
}

fn encode_sha256(digest: impl IntoIterator<Item = u8>) -> String {
    let mut encoded = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        write!(encoded, "{byte:02x}").expect("writing to a string cannot fail");
    }
    encoded
}

fn schedule_key(namespace: &[u8], value: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(namespace);
    digest.update(b"\0");
    digest.update(value.as_bytes());
    encode_sha256(digest.finalize())
}

fn recipe_sha256(bytes: &[u8]) -> String {
    encode_sha256(Sha256::digest(bytes))
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn stored_recipe_name(
    job: &ScheduledJob,
    format: crate::recipe::validate_recipe::RecipeFileFormat,
) -> String {
    let origin = job
        .origin_key
        .clone()
        .unwrap_or_else(|| schedule_key(b"praxis-schedule-created-v1", &job.id));
    let job_key = schedule_key(b"praxis-schedule-id-v1", &job.id);
    let extension = match format {
        crate::recipe::validate_recipe::RecipeFileFormat::Json => "json",
        crate::recipe::validate_recipe::RecipeFileFormat::Yaml => "yaml",
    };
    format!("{origin}-{}.{}", &job_key[..16], extension)
}

fn validate_stored_recipe_name(source: &str) -> Result<(), SchedulerError> {
    let path = Path::new(source);
    let mut components = path.components();
    let is_single_component = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    let extension_is_valid = path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "yaml" | "yml" | "json"
            )
        });
    if !is_single_component || !extension_is_valid || source.len() > 128 {
        return Err(SchedulerError::ScheduleValidationError(
            "stored recipe name is invalid".to_string(),
        ));
    }
    Ok(())
}

fn stored_recipe_path(storage_path: &Path, source: &str) -> Result<PathBuf, SchedulerError> {
    validate_stored_recipe_name(source)?;
    Ok(scheduled_recipes_dir(storage_path).join(source))
}

fn validate_schedule_parameters(parameters: &[(String, String)]) -> Result<(), SchedulerError> {
    let total_bytes = parameters.iter().try_fold(0usize, |total, (key, value)| {
        total.checked_add(key.len())?.checked_add(value.len())
    });
    if parameters.len() > MAX_SCHEDULE_PARAMETERS
        || total_bytes.is_none_or(|total| total > MAX_SCHEDULE_PARAMETERS_BYTES)
    {
        return Err(SchedulerError::ScheduleValidationError(
            "schedule parameters exceed their limit".to_string(),
        ));
    }
    Ok(())
}

fn validate_job_metadata(job: &ScheduledJob) -> Result<String, SchedulerError> {
    if !validate_schedule_id(&job.id) {
        return Err(SchedulerError::ScheduleValidationError(
            "schedule name is invalid".to_string(),
        ));
    }
    if job.origin_key.as_ref().is_some_and(|key| !is_sha256(key)) {
        return Err(SchedulerError::ScheduleValidationError(
            "schedule origin is invalid".to_string(),
        ));
    }
    validate_schedule_parameters(&job.parameters)?;
    normalize_cron_expression(&job.cron)
}

fn read_validated_schedule_recipe(source_path: &Path) -> Result<Vec<u8>, SchedulerError> {
    let mut source = open_regular_schedule_recipe(source_path)
        .map_err(|_| SchedulerError::RecipeLoadError("Cannot read recipe file".to_string()))?;
    let metadata = source
        .metadata()
        .map_err(|_| SchedulerError::RecipeLoadError("Cannot inspect recipe file".to_string()))?;
    if metadata.len() > MAX_SCHEDULE_RECIPE_BYTES {
        return Err(SchedulerError::RecipeLoadError(format!(
            "Recipe file exceeds the {MAX_SCHEDULE_RECIPE_BYTES} byte limit"
        )));
    }

    let mut bytes = Vec::new();
    source
        .by_ref()
        .take(MAX_SCHEDULE_RECIPE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SchedulerError::RecipeLoadError("Cannot read recipe file".to_string()))?;
    if bytes.len() as u64 > MAX_SCHEDULE_RECIPE_BYTES {
        return Err(SchedulerError::RecipeLoadError(format!(
            "Recipe file exceeds the {MAX_SCHEDULE_RECIPE_BYTES} byte limit"
        )));
    }

    let format = recipe_file_format(source_path);
    let content = std::str::from_utf8(&bytes).map_err(|_| {
        SchedulerError::RecipeLoadError(SchedulerRecipeError::GenericParse(format).to_string())
    })?;
    validate_recipe_for_scheduling(content, None, format)
        .map_err(|error| SchedulerError::RecipeLoadError(error.to_string()))?;

    Ok(bytes)
}

fn read_validated_stored_recipe(
    storage_path: &Path,
    source: &str,
    expected_sha256: &str,
) -> Result<String, SchedulerError> {
    let recipe_path = stored_recipe_path(storage_path, source)?;
    let content = read_private_text_file(&recipe_path, MAX_SCHEDULE_RECIPE_BYTES as usize)
        .map_err(SchedulerError::StorageError)?;
    if !is_sha256(expected_sha256) || recipe_sha256(content.as_bytes()) != expected_sha256 {
        return Err(SchedulerError::RecipeLoadError(
            "Stored recipe digest does not match scheduler state".to_string(),
        ));
    }
    validate_recipe_for_scheduling(&content, None, recipe_file_format(&recipe_path))
        .map_err(|error| SchedulerError::RecipeLoadError(error.to_string()))?;
    Ok(content)
}

async fn persist_jobs(
    storage_path: &Path,
    jobs: &Arc<Mutex<JobsMap>>,
) -> Result<(), SchedulerError> {
    let jobs_guard = jobs.lock().await;
    let mut list: Vec<ScheduledJob> = jobs_guard.values().map(|(_, job)| job.clone()).collect();
    list.sort_by(|left, right| left.id.cmp(&right.id));
    let data = serde_json::to_string_pretty(&list)?;
    if data.len() > MAX_SCHEDULER_STATE_BYTES {
        return Err(SchedulerError::PersistError(
            "scheduler state exceeds its limit".to_string(),
        ));
    }
    write_private_file(storage_path, &data).map_err(SchedulerError::StorageError)
}

fn clear_running_state(job: &mut ScheduledJob) -> bool {
    let changed = job.currently_running
        || job.current_session_id.is_some()
        || job.process_start_time.is_some();
    job.currently_running = false;
    job.current_session_id = None;
    job.process_start_time = None;
    changed
}

type ServicesCell = Arc<tokio::sync::SetOnce<Weak<StateMachineServices>>>;

pub struct Scheduler {
    tokio_scheduler: TokioJobScheduler,
    jobs: Arc<Mutex<JobsMap>>,
    storage_path: PathBuf,
    running_tasks: Arc<Mutex<RunningTasksMap>>,
    mutation_lock: Mutex<()>,
    session_manager: Arc<SessionManager>,
    /// Weak because the services hold the scheduler.
    services: ServicesCell,
}

impl Scheduler {
    pub async fn new(
        storage_path: PathBuf,
        session_manager: Arc<SessionManager>,
    ) -> Result<Arc<Self>, SchedulerError> {
        let internal_scheduler = TokioJobScheduler::new()
            .await
            .map_err(|e| SchedulerError::SchedulerInternalError(e.to_string()))?;

        let jobs = Arc::new(Mutex::new(HashMap::new()));
        let running_tasks = Arc::new(Mutex::new(HashMap::new()));

        let arc_self = Arc::new(Self {
            tokio_scheduler: internal_scheduler,
            jobs,
            storage_path,
            running_tasks,
            mutation_lock: Mutex::new(()),
            session_manager,
            services: Arc::new(tokio::sync::SetOnce::new()),
        });

        arc_self.load_jobs_from_storage().await?;
        arc_self
            .tokio_scheduler
            .start()
            .await
            .map_err(|e| SchedulerError::SchedulerInternalError(e.to_string()))?;

        Ok(arc_self)
    }

    fn create_cron_task(&self, job: ScheduledJob) -> Result<Job, SchedulerError> {
        let job_for_task = job.clone();
        let jobs_arc = self.jobs.clone();
        let storage_path = self.storage_path.clone();
        let running_tasks_arc = self.running_tasks.clone();
        let services_cell = self.services.clone();

        let cron = normalize_cron_expression(&job.cron)?;

        let local_tz = Local::now().timezone();

        Job::new_async_tz(&cron, local_tz, move |_uuid, _l| {
            tracing::info!("Scheduled task triggered");
            let task_job_id = job_for_task.id.clone();
            let current_jobs_arc = jobs_arc.clone();
            let local_storage_path = storage_path.clone();
            let job_to_execute = job_for_task.clone();
            let running_tasks = running_tasks_arc.clone();
            let services_cell = services_cell.clone();

            Box::pin(async move {
                let Some(services) = services_cell.wait().await.upgrade() else {
                    tracing::error!("Scheduled task skipped because runtime is shutting down");
                    return;
                };
                let should_execute = {
                    let jobs_guard = current_jobs_arc.lock().await;
                    jobs_guard
                        .get(&task_job_id)
                        .map(|(_, j)| !j.paused)
                        .unwrap_or(false)
                };

                if !should_execute {
                    return;
                }

                let current_time = Utc::now();
                {
                    let mut jobs_guard = current_jobs_arc.lock().await;
                    if let Some((_, job)) = jobs_guard.get_mut(&task_job_id) {
                        job.last_run = Some(current_time);
                        job.currently_running = true;
                        job.process_start_time = Some(current_time);
                    }
                }

                if persist_jobs(&local_storage_path, &current_jobs_arc)
                    .await
                    .is_err()
                {
                    tracing::error!("Failed to persist scheduled task status");
                }

                let cancel_token = CancellationToken::new();
                {
                    let mut tasks = running_tasks.lock().await;
                    tasks.insert(task_job_id.clone(), cancel_token.clone());
                }

                let result = execute_job(
                    job_to_execute,
                    local_storage_path.clone(),
                    current_jobs_arc.clone(),
                    task_job_id.clone(),
                    cancel_token.clone(),
                    services,
                )
                .await;

                {
                    let mut tasks = running_tasks.lock().await;
                    tasks.remove(&task_job_id);
                }

                {
                    let mut jobs_guard = current_jobs_arc.lock().await;
                    if let Some((_, job)) = jobs_guard.get_mut(&task_job_id) {
                        job.currently_running = false;
                        job.current_session_id = None;
                        job.process_start_time = None;
                    }
                }

                if persist_jobs(&local_storage_path, &current_jobs_arc)
                    .await
                    .is_err()
                {
                    tracing::error!("Failed to persist scheduled task completion");
                }

                match result {
                    Ok(_) => tracing::info!("Scheduled task completed"),
                    Err(_) => {
                        tracing::error!("Scheduled task failed");
                    }
                }
            })
        })
        .map_err(|e| SchedulerError::CronParseError(e.to_string()))
    }

    pub async fn add_scheduled_job(
        &self,
        mut original_job_spec: ScheduledJob,
    ) -> Result<(), SchedulerError> {
        original_job_spec.origin_key = Some(
            schedule_origin_key(Path::new(&original_job_spec.source)).map_err(|_| {
                SchedulerError::RecipeLoadError("Recipe path is invalid".to_string())
            })?,
        );
        let _mutation_guard = self.mutation_lock.lock().await;
        self.add_scheduled_job_inner(original_job_spec, None).await
    }

    pub async fn add_scheduled_job_with_recipe(
        &self,
        original_job_spec: ScheduledJob,
        validated_recipe: ValidatedScheduleRecipe,
    ) -> Result<(), SchedulerError> {
        let _mutation_guard = self.mutation_lock.lock().await;
        self.add_scheduled_job_inner(original_job_spec, Some(validated_recipe))
            .await
    }

    async fn add_scheduled_job_inner(
        &self,
        original_job_spec: ScheduledJob,
        validated_recipe: Option<ValidatedScheduleRecipe>,
    ) -> Result<(), SchedulerError> {
        {
            let jobs_guard = self.jobs.lock().await;
            if jobs_guard.contains_key(&original_job_spec.id) {
                return Err(SchedulerError::JobIdExists(original_job_spec.id.clone()));
            }
        }
        let mut stored_job = original_job_spec;
        stored_job.cron = validate_job_metadata(&stored_job)?;
        let (original_recipe_path, recipe_bytes) = if let Some(validated_recipe) = validated_recipe
        {
            (validated_recipe.source, validated_recipe.bytes)
        } else {
            let original_recipe_path = PathBuf::from(&stored_job.source);
            let recipe_bytes = read_validated_schedule_recipe(&original_recipe_path)?;
            (original_recipe_path, recipe_bytes)
        };
        let format = recipe_file_format(&original_recipe_path);
        let recipe_content = std::str::from_utf8(&recipe_bytes).map_err(|_| {
            SchedulerError::RecipeLoadError("Recipe file must be valid UTF-8".to_string())
        })?;
        validate_recipe_for_scheduling(recipe_content, None, format)
            .map_err(|error| SchedulerError::RecipeLoadError(error.to_string()))?;
        stored_job.recipe_sha256 = recipe_sha256(&recipe_bytes);
        let destination_filename = stored_recipe_name(&stored_job, format);
        let destination_recipe_path =
            scheduled_recipes_dir(&self.storage_path).join(&destination_filename);
        write_schedule_recipe_bytes(&destination_recipe_path, &recipe_bytes)?;

        stored_job.source = destination_filename;
        stored_job.currently_running = false;
        stored_job.current_session_id = None;
        stored_job.process_start_time = None;

        let cron_task = match self.create_cron_task(stored_job.clone()) {
            Ok(task) => task,
            Err(error) => {
                let _ = remove_private_file(&destination_recipe_path);
                return Err(error);
            }
        };

        let job_uuid = match self.tokio_scheduler.add(cron_task).await {
            Ok(job_uuid) => job_uuid,
            Err(error) => {
                let _ = remove_private_file(&destination_recipe_path);
                return Err(SchedulerError::SchedulerInternalError(error.to_string()));
            }
        };

        let stored_job_id = stored_job.id.clone();
        {
            let mut jobs_guard = self.jobs.lock().await;
            jobs_guard.insert(stored_job_id.clone(), (job_uuid, stored_job));
        }

        if let Err(error) = persist_jobs(&self.storage_path, &self.jobs).await {
            self.jobs.lock().await.remove(&stored_job_id);
            let _ = self.tokio_scheduler.remove(&job_uuid).await;
            let _ = remove_private_file(&destination_recipe_path);
            return Err(error);
        }
        Ok(())
    }

    pub async fn schedule_recipe(
        &self,
        recipe_path: PathBuf,
        cron_schedule: Option<String>,
    ) -> Result<(), SchedulerError> {
        let origin_key = schedule_origin_key(&recipe_path)
            .map_err(|_| SchedulerError::RecipeLoadError("Recipe path is invalid".to_string()))?;
        let _mutation_guard = self.mutation_lock.lock().await;

        let existing_job_id = {
            let jobs_guard = self.jobs.lock().await;
            jobs_guard
                .iter()
                .find(|(_, (_, job))| job.origin_key.as_deref() == Some(origin_key.as_str()))
                .map(|(id, _)| id.clone())
        };

        match cron_schedule {
            Some(cron) => {
                if let Some(job_id) = existing_job_id {
                    let recipe_bytes = read_validated_schedule_recipe(&recipe_path)?;
                    let normalized_cron = normalize_cron_expression(&cron)?;
                    let (stored_source, previous_digest, current_cron) = {
                        let jobs_guard = self.jobs.lock().await;
                        let (_, job) = jobs_guard
                            .get(&job_id)
                            .ok_or_else(|| SchedulerError::JobNotFound(job_id.clone()))?;
                        if job.currently_running {
                            return Err(SchedulerError::JobRunning);
                        }
                        (
                            job.source.clone(),
                            job.recipe_sha256.clone(),
                            job.cron.clone(),
                        )
                    };
                    let snapshot_path = stored_recipe_path(&self.storage_path, &stored_source)?;
                    let previous =
                        read_private_text_file(&snapshot_path, MAX_SCHEDULE_RECIPE_BYTES as usize)
                            .map_err(SchedulerError::StorageError)?;
                    let updated_digest = recipe_sha256(&recipe_bytes);
                    write_schedule_recipe_bytes(&snapshot_path, &recipe_bytes)?;
                    {
                        let mut jobs_guard = self.jobs.lock().await;
                        let (_, job) = jobs_guard
                            .get_mut(&job_id)
                            .ok_or_else(|| SchedulerError::JobNotFound(job_id.clone()))?;
                        job.recipe_sha256 = updated_digest;
                    }
                    let update_result = if normalized_cron == current_cron {
                        persist_jobs(&self.storage_path, &self.jobs).await
                    } else {
                        self.update_schedule_inner(&job_id, normalized_cron).await
                    };
                    if let Err(error) = update_result {
                        if let Some((_, job)) = self.jobs.lock().await.get_mut(&job_id) {
                            job.recipe_sha256 = previous_digest;
                        }
                        write_private_file(&snapshot_path, &previous)
                            .map_err(SchedulerError::StorageError)?;
                        return Err(error);
                    }
                    Ok(())
                } else {
                    let recipe_bytes = read_validated_schedule_recipe(&recipe_path)?;
                    let job_id = self.generate_unique_job_id(&recipe_path).await;
                    let job = ScheduledJob {
                        id: job_id,
                        source: recipe_path.to_string_lossy().into_owned(),
                        cron,
                        last_run: None,
                        currently_running: false,
                        paused: false,
                        current_session_id: None,
                        process_start_time: None,
                        parameters: vec![],
                        origin_key: Some(origin_key),
                        recipe_sha256: String::new(),
                    };
                    self.add_scheduled_job_inner(
                        job,
                        Some(ValidatedScheduleRecipe::new(recipe_bytes, recipe_path)),
                    )
                    .await
                }
            }
            None => {
                if let Some(job_id) = existing_job_id {
                    self.remove_scheduled_job_inner(&job_id).await
                } else {
                    Ok(())
                }
            }
        }
    }

    async fn generate_unique_job_id(&self, path: &Path) -> String {
        let raw_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unnamed");
        let mut base_id: String = raw_id
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | ' ') {
                    character
                } else {
                    '_'
                }
            })
            .take(MAX_SCHEDULE_ID_BYTES.saturating_sub(12))
            .collect();
        if base_id.trim().is_empty() {
            base_id = "unnamed".to_string();
        }

        let jobs_guard = self.jobs.lock().await;
        let mut id = base_id.clone();
        let mut counter = 1;

        while jobs_guard.contains_key(&id) {
            id = format!("{}_{}", base_id, counter);
            counter += 1;
        }

        id
    }

    async fn load_jobs_from_storage(self: &Arc<Self>) -> Result<(), SchedulerError> {
        let data = match read_private_text_file(&self.storage_path, MAX_SCHEDULER_STATE_BYTES) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(SchedulerError::StorageError(error)),
        };
        let mut list: Vec<ScheduledJob> = serde_json::from_str(&data).map_err(|_| {
            SchedulerError::PersistError("scheduler state is not valid JSON".to_string())
        })?;
        if list.len() > MAX_SCHEDULE_JOBS {
            return Err(SchedulerError::ScheduleValidationError(
                "scheduler contains too many jobs".to_string(),
            ));
        }

        let mut ids = HashSet::with_capacity(list.len());
        let mut sources = HashSet::with_capacity(list.len());
        let mut reset_stale_running_state = false;
        for job in &mut list {
            job.cron = validate_job_metadata(job)?;
            validate_stored_recipe_name(&job.source)?;
            if !ids.insert(job.id.clone()) || !sources.insert(job.source.clone()) {
                return Err(SchedulerError::ScheduleValidationError(
                    "scheduler state contains duplicate jobs".to_string(),
                ));
            }
            read_validated_stored_recipe(&self.storage_path, &job.source, &job.recipe_sha256)?;
            reset_stale_running_state |= clear_running_state(job);
        }

        for job_to_load in list {
            let cron_task = self.create_cron_task(job_to_load.clone())?;
            let job_uuid = self
                .tokio_scheduler
                .add(cron_task)
                .await
                .map_err(|error| SchedulerError::SchedulerInternalError(error.to_string()))?;

            let mut jobs_guard = self.jobs.lock().await;
            jobs_guard.insert(job_to_load.id.clone(), (job_uuid, job_to_load));
        }
        if reset_stale_running_state {
            persist_jobs(&self.storage_path, &self.jobs).await?;
        }
        Ok(())
    }

    pub async fn list_scheduled_jobs(&self) -> Vec<ScheduledJob> {
        let mut jobs: Vec<ScheduledJob> = self
            .jobs
            .lock()
            .await
            .values()
            .map(|(_, j)| j.clone())
            .collect();
        jobs.sort_by(|a, b| a.id.cmp(&b.id));
        jobs
    }

    pub async fn remove_scheduled_job(&self, id: &str) -> Result<(), SchedulerError> {
        let _mutation_guard = self.mutation_lock.lock().await;
        self.remove_scheduled_job_inner(id).await
    }

    async fn remove_scheduled_job_inner(&self, id: &str) -> Result<(), SchedulerError> {
        let (job_uuid, job) = {
            let jobs_guard = self.jobs.lock().await;
            match jobs_guard.get(id) {
                Some((_, job)) if job.currently_running => {
                    return Err(SchedulerError::JobRunning);
                }
                Some((uuid, job)) => (*uuid, job.clone()),
                None => return Err(SchedulerError::JobNotFound(id.to_string())),
            }
        };

        self.tokio_scheduler
            .remove(&job_uuid)
            .await
            .map_err(|e| SchedulerError::SchedulerInternalError(e.to_string()))?;

        self.jobs.lock().await.remove(id);
        if let Err(error) = persist_jobs(&self.storage_path, &self.jobs).await {
            let rollback_task = self.create_cron_task(job.clone())?;
            let rollback_uuid =
                self.tokio_scheduler
                    .add(rollback_task)
                    .await
                    .map_err(|rollback_error| {
                        SchedulerError::SchedulerInternalError(rollback_error.to_string())
                    })?;
            self.jobs
                .lock()
                .await
                .insert(id.to_string(), (rollback_uuid, job));
            return Err(error);
        }
        let recipe_path = stored_recipe_path(&self.storage_path, &job.source)?;
        remove_private_file(&recipe_path).map_err(SchedulerError::StorageError)?;
        Ok(())
    }

    pub async fn sessions(
        &self,
        sched_id: &str,
        limit: usize,
    ) -> Result<Vec<(String, Session)>, SchedulerError> {
        let all_sessions = self
            .session_manager
            .list_sessions()
            .await
            .map_err(|e| SchedulerError::StorageError(io::Error::other(e)))?;

        let mut schedule_sessions: Vec<(String, Session)> = all_sessions
            .into_iter()
            .filter(|s| s.schedule_id.as_deref() == Some(sched_id))
            .map(|s| (s.id.clone(), s))
            .collect();

        schedule_sessions.sort_by_key(|(_, session)| std::cmp::Reverse(session.created_at));
        schedule_sessions.truncate(limit);

        Ok(schedule_sessions)
    }

    pub async fn run_now(&self, sched_id: &str) -> Result<String, SchedulerError> {
        let job_to_run = {
            let _mutation_guard = self.mutation_lock.lock().await;
            let job_to_run = {
                let mut jobs_guard = self.jobs.lock().await;
                match jobs_guard.get_mut(sched_id) {
                    Some((_, job)) => {
                        if job.currently_running {
                            return Err(SchedulerError::JobAlreadyRunning);
                        }
                        job.currently_running = true;
                        job.process_start_time = Some(Utc::now());
                        job.clone()
                    }
                    None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
                }
            };
            if let Err(error) = persist_jobs(&self.storage_path, &self.jobs).await {
                if let Some((_, job)) = self.jobs.lock().await.get_mut(sched_id) {
                    clear_running_state(job);
                }
                return Err(error);
            }
            job_to_run
        };

        let cancel_token = CancellationToken::new();
        {
            let mut tasks = self.running_tasks.lock().await;
            tasks.insert(sched_id.to_string(), cancel_token.clone());
        }

        let result = match self.services.get().and_then(Weak::upgrade) {
            Some(services) => {
                execute_job(
                    job_to_run,
                    self.storage_path.clone(),
                    self.jobs.clone(),
                    sched_id.to_string(),
                    cancel_token.clone(),
                    services,
                )
                .await
            }
            None => Err(anyhow!("No goose services are attached to run the job")),
        };
        let was_cancelled = cancel_token.is_cancelled();

        {
            let mut tasks = self.running_tasks.lock().await;
            tasks.remove(sched_id);
        }

        {
            let mut jobs_guard = self.jobs.lock().await;
            if let Some((_, job)) = jobs_guard.get_mut(sched_id) {
                job.currently_running = false;
                job.current_session_id = None;
                job.process_start_time = None;
                job.last_run = Some(Utc::now());
            }
        }

        persist_jobs(&self.storage_path, &self.jobs).await?;

        match result {
            _ if was_cancelled => Err(SchedulerError::JobCancelled),
            Ok(session_id) => Ok(session_id),
            Err(error) => Err(SchedulerError::AnyhowError(error)),
        }
    }

    pub async fn pause_schedule(&self, sched_id: &str) -> Result<(), SchedulerError> {
        let _mutation_guard = self.mutation_lock.lock().await;
        let previous_paused = {
            let mut jobs_guard = self.jobs.lock().await;
            match jobs_guard.get_mut(sched_id) {
                Some((_, job)) => {
                    if job.currently_running {
                        return Err(SchedulerError::JobRunning);
                    }
                    let previous = job.paused;
                    job.paused = true;
                    previous
                }
                None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
            }
        };

        if let Err(error) = persist_jobs(&self.storage_path, &self.jobs).await {
            if let Some((_, job)) = self.jobs.lock().await.get_mut(sched_id) {
                job.paused = previous_paused;
            }
            return Err(error);
        }
        Ok(())
    }

    pub async fn unpause_schedule(&self, sched_id: &str) -> Result<(), SchedulerError> {
        let _mutation_guard = self.mutation_lock.lock().await;
        let previous_paused = {
            let mut jobs_guard = self.jobs.lock().await;
            match jobs_guard.get_mut(sched_id) {
                Some((_, job)) => {
                    let previous = job.paused;
                    job.paused = false;
                    previous
                }
                None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
            }
        };

        if let Err(error) = persist_jobs(&self.storage_path, &self.jobs).await {
            if let Some((_, job)) = self.jobs.lock().await.get_mut(sched_id) {
                job.paused = previous_paused;
            }
            return Err(error);
        }
        Ok(())
    }

    pub async fn update_schedule(
        &self,
        sched_id: &str,
        new_cron: String,
    ) -> Result<(), SchedulerError> {
        let _mutation_guard = self.mutation_lock.lock().await;
        self.update_schedule_inner(sched_id, new_cron).await
    }

    async fn update_schedule_inner(
        &self,
        sched_id: &str,
        new_cron: String,
    ) -> Result<(), SchedulerError> {
        let normalized_cron = normalize_cron_expression(&new_cron)?;
        let (old_uuid, old_job, updated_job) = {
            let jobs_guard = self.jobs.lock().await;
            match jobs_guard.get(sched_id) {
                Some((uuid, job)) => {
                    if job.currently_running {
                        return Err(SchedulerError::JobRunning);
                    }
                    if normalized_cron == job.cron {
                        return Ok(());
                    }
                    let mut updated_job = job.clone();
                    updated_job.cron = normalized_cron;
                    (*uuid, job.clone(), updated_job)
                }
                None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
            }
        };
        let cron_task = self.create_cron_task(updated_job.clone())?;
        let new_uuid = self
            .tokio_scheduler
            .add(cron_task)
            .await
            .map_err(|error| SchedulerError::SchedulerInternalError(error.to_string()))?;

        if let Err(error) = self.tokio_scheduler.remove(&old_uuid).await {
            let _ = self.tokio_scheduler.remove(&new_uuid).await;
            return Err(SchedulerError::SchedulerInternalError(error.to_string()));
        }

        {
            let mut jobs_guard = self.jobs.lock().await;
            jobs_guard.insert(sched_id.to_string(), (new_uuid, updated_job));
        }

        if let Err(error) = persist_jobs(&self.storage_path, &self.jobs).await {
            let _ = self.tokio_scheduler.remove(&new_uuid).await;
            let rollback_task = self.create_cron_task(old_job.clone())?;
            let rollback_uuid =
                self.tokio_scheduler
                    .add(rollback_task)
                    .await
                    .map_err(|rollback_error| {
                        SchedulerError::SchedulerInternalError(rollback_error.to_string())
                    })?;
            self.jobs
                .lock()
                .await
                .insert(sched_id.to_string(), (rollback_uuid, old_job));
            return Err(error);
        }
        Ok(())
    }

    pub async fn kill_running_job(&self, sched_id: &str) -> Result<(), SchedulerError> {
        let _mutation_guard = self.mutation_lock.lock().await;
        {
            let jobs_guard = self.jobs.lock().await;
            match jobs_guard.get(sched_id) {
                Some((_, job)) if !job.currently_running => {
                    return Err(SchedulerError::JobNotRunning);
                }
                None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
                _ => {}
            }
        }

        let token = {
            let mut tasks = self.running_tasks.lock().await;
            tasks.remove(sched_id)
        };
        if let Some(token) = token {
            token.cancel();
        }

        {
            let mut jobs_guard = self.jobs.lock().await;
            match jobs_guard.get_mut(sched_id) {
                Some((_, job)) => {
                    clear_running_state(job);
                }
                None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
            }
        }

        persist_jobs(&self.storage_path, &self.jobs).await
    }

    pub async fn get_running_job_info(
        &self,
        sched_id: &str,
    ) -> Result<Option<(String, DateTime<Utc>)>, SchedulerError> {
        let jobs_guard = self.jobs.lock().await;
        match jobs_guard.get(sched_id) {
            Some((_, job)) if job.currently_running => {
                match (&job.current_session_id, &job.process_start_time) {
                    (Some(sid), Some(start)) => Ok(Some((sid.clone(), *start))),
                    _ => Ok(None),
                }
            }
            Some(_) => Ok(None),
            None => Err(SchedulerError::JobNotFound(sched_id.to_string())),
        }
    }
}

#[allow(clippy::too_many_lines)]
async fn execute_job(
    job: ScheduledJob,
    storage_path: PathBuf,
    jobs: Arc<Mutex<JobsMap>>,
    job_id: String,
    cancel_token: CancellationToken,
    services: Arc<StateMachineServices>,
) -> Result<String> {
    let recipe_content =
        read_validated_stored_recipe(&storage_path, &job.source, &job.recipe_sha256)?;
    let recipe_dir = scheduled_recipes_dir(&storage_path);

    let recipe: Recipe = build_recipe_from_template(
        recipe_content,
        &recipe_dir,
        job.parameters.clone(),
        None::<fn(&str, &str) -> anyhow::Result<String>>,
    )
    .map_err(|e| anyhow!(e.to_string()))?;

    let (provider_name, model_config) =
        resolve_provider_and_model_config(Config::global(), None, recipe.settings.as_ref()).await?;
    let model_config = model_config.with_cache_ttl_clamped();

    let session = services
        .session_manager
        .create_session(
            std::env::current_dir()?,
            format!("Scheduled job: {}", job.id),
            SessionType::Scheduled,
            GooseMode::Auto,
        )
        .await?;
    services.touch_session(&session.id).await;
    let result: Result<String> = async {
        let mut extensions =
            resolve_extensions_for_new_session(recipe.extensions.as_deref(), None)?;
        if recipe.extensions.is_none() {
            extensions.extend(crate::plugins::mcp_servers::enabled_plugin_mcp_servers(
                Config::global(),
                std::env::current_dir().ok().as_deref(),
            )?);
        }
        for ext in &extensions {
            services.enable_extension(&session.id, ext.clone()).await?;
        }

        services
            .switch_provider(&session.id, &provider_name, model_config)
            .await?;
        services
            .update_goose_mode(GooseMode::Auto, &session.id)
            .await?;

        let mut jobs_guard = jobs.lock().await;
        if let Some((_, job_def)) = jobs_guard.get_mut(job_id.as_str()) {
            job_def.current_session_id = Some(session.id.clone());
        }
        drop(jobs_guard);

        let start_time = std::time::Instant::now();

        tracing::info!(
            monotonic_counter.goose.session_starts = 1,
            session_type = "schedule",
            interface = "scheduler",
            interactive = false,
            "Scheduled session started"
        );

        tracing::info!(
            monotonic_counter.goose.recipe_runs = 1,
            session_type = "schedule",
            interface = "scheduler",
            "Recipe execution started"
        );

        let prompt_text = recipe
            .prompt
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                recipe
                    .instructions
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
            })
            .ok_or_else(|| {
                anyhow!("Recipe must specify at least one of `instructions` or `prompt`.")
            })?;

        let user_message = Message::user().with_text(prompt_text);
        let mut conversation = Conversation::new_unvalidated(vec![user_message.clone()]);

        services
            .session_manager
            .update(&session.id)
            .schedule_id(Some(job.id.clone()))
            .recipe(Some(recipe.clone()))
            .apply()
            .await?;

        let session_config = SessionConfig {
            id: session.id.clone(),
            schedule_id: Some(job.id.clone()),
            max_turns: recipe
                .settings
                .as_ref()
                .and_then(|s| s.max_turns)
                .map(|turns| u32::try_from(turns).unwrap_or(u32::MAX)),
        };

        let stream = services
            .reply(user_message, session_config, Some(cancel_token.clone()))
            .await?;

        use futures::StreamExt;
        let mut stream = std::pin::pin!(stream);

        let mut stream_error = false;
        while let Some(message_result) = stream.next().await {
            tokio::task::yield_now().await;

            match message_result {
                Ok(AgentEvent::Message(msg)) => {
                    conversation.push(msg);
                }
                Ok(AgentEvent::HistoryReplaced(updated)) => {
                    conversation = updated;
                }
                Ok(_) => {}
                Err(_) => {
                    tracing::error!("Scheduled agent stream failed");
                    stream_error = true;
                    break;
                }
            }
        }

        {
            let session_duration = start_time.elapsed();
            let exit_type = if stream_error { "error" } else { "normal" };
            let (total_tokens, message_count) = services
                .session_manager
                .get_session(&session.id, false)
                .await
                .map(|s| (s.usage.total_tokens.unwrap_or(0), s.message_count))
                .unwrap_or((0, 0));

            tracing::info!(
                monotonic_counter.goose.session_completions = 1,
                session_type = "schedule",
                interface = "scheduler",
                exit_type,
                duration_ms = session_duration.as_millis() as u64,
                total_tokens,
                message_count,
                "Session completed"
            );

            tracing::info!(
                monotonic_counter.goose.session_duration_ms = session_duration.as_millis() as u64,
                session_type = "schedule",
                interface = "scheduler",
                "Session duration"
            );

            if total_tokens > 0 {
                tracing::info!(
                    monotonic_counter.goose.session_tokens = total_tokens,
                    session_type = "schedule",
                    interface = "scheduler",
                    "Session tokens"
                );
            }
        }

        Ok(session.id.clone())
    }
    .await;
    services.release_session_if_closed(&session.id).await;
    result
}

#[async_trait]
impl SchedulerTrait for Scheduler {
    /// A job that comes due before this waits for it.
    fn run_jobs_on(&self, services: &Arc<StateMachineServices>) {
        let _ = self.services.set(Arc::downgrade(services));
    }

    async fn add_scheduled_job(&self, job: ScheduledJob) -> Result<(), SchedulerError> {
        self.add_scheduled_job(job).await
    }

    async fn add_scheduled_job_with_recipe(
        &self,
        job: ScheduledJob,
        validated_recipe: ValidatedScheduleRecipe,
    ) -> Result<(), SchedulerError> {
        self.add_scheduled_job_with_recipe(job, validated_recipe)
            .await
    }

    async fn schedule_recipe(
        &self,
        recipe_path: PathBuf,
        cron_schedule: Option<String>,
    ) -> Result<(), SchedulerError> {
        self.schedule_recipe(recipe_path, cron_schedule).await
    }

    async fn list_scheduled_jobs(&self) -> Vec<ScheduledJob> {
        self.list_scheduled_jobs().await
    }

    async fn remove_scheduled_job(&self, id: &str) -> Result<(), SchedulerError> {
        self.remove_scheduled_job(id).await
    }

    async fn pause_schedule(&self, id: &str) -> Result<(), SchedulerError> {
        self.pause_schedule(id).await
    }

    async fn unpause_schedule(&self, id: &str) -> Result<(), SchedulerError> {
        self.unpause_schedule(id).await
    }

    async fn run_now(&self, id: &str) -> Result<String, SchedulerError> {
        self.run_now(id).await
    }

    async fn sessions(
        &self,
        sched_id: &str,
        limit: usize,
    ) -> Result<Vec<(String, Session)>, SchedulerError> {
        self.sessions(sched_id, limit).await
    }

    async fn update_schedule(
        &self,
        sched_id: &str,
        new_cron: String,
    ) -> Result<(), SchedulerError> {
        self.update_schedule(sched_id, new_cron).await
    }

    async fn kill_running_job(&self, sched_id: &str) -> Result<(), SchedulerError> {
        self.kill_running_job(sched_id).await
    }

    async fn get_running_job_info(
        &self,
        sched_id: &str,
    ) -> Result<Option<(String, DateTime<Utc>)>, SchedulerError> {
        self.get_running_job_info(sched_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use tempfile::tempdir;
    use tokio::time::{sleep, Duration};

    #[test]
    fn current_cron_formats_have_one_runtime_representation() {
        assert_eq!(
            normalize_cron_expression("0 9 * * 1").unwrap(),
            "0 0 9 * * 1"
        );
        assert_eq!(
            normalize_cron_expression("0 0 9 * * 1").unwrap(),
            "0 0 9 * * 1"
        );
        assert_eq!(normalize_cron_expression("@daily").unwrap(), "0 0 0 * * *");
        assert!(normalize_cron_expression("@reboot").is_err());
    }

    fn create_test_recipe(dir: &Path, name: &str) -> PathBuf {
        let recipe_path = dir.join(format!("{}.yaml", name));
        fs::write(
            &recipe_path,
            format!(
                "version: 1.0.0\n\
                 title: {name}\n\
                 description: Scheduler test recipe\n\
                 prompt: test\n"
            ),
        )
        .unwrap();
        recipe_path
    }

    fn write_stored_job(storage_path: &Path, id: &str, recipe_bytes: &[u8]) -> ScheduledJob {
        let source = format!("{id}.yaml");
        write_schedule_recipe_bytes(
            &scheduled_recipes_dir(storage_path).join(&source),
            recipe_bytes,
        )
        .unwrap();
        ScheduledJob {
            id: id.to_string(),
            source,
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: Vec::new(),
            origin_key: None,
            recipe_sha256: recipe_sha256(recipe_bytes),
        }
    }

    fn persist_stored_jobs(storage_path: &Path, jobs: &[ScheduledJob]) {
        write_private_file(storage_path, &serde_json::to_string_pretty(jobs).unwrap()).unwrap();
    }

    #[tokio::test]
    async fn scheduler_startup_rejects_corrupt_unknown_and_traversing_state() {
        for state in [
            "not-json".to_string(),
            serde_json::json!([{
                "id": "unknown-field",
                "source": "unknown-field.yaml",
                "cron": "0 0 0 1 1 *",
                "last_run": null,
                "currently_running": false,
                "paused": false,
                "current_session_id": null,
                "process_start_time": null,
                "parameters": [],
                "origin_key": null,
                "recipe_sha256": "0".repeat(64),
                "unexpected": true
            }])
            .to_string(),
            serde_json::to_string(&[ScheduledJob {
                id: "traversal".to_string(),
                source: "../outside.yaml".to_string(),
                cron: "0 0 0 1 1 *".to_string(),
                last_run: None,
                currently_running: false,
                paused: false,
                current_session_id: None,
                process_start_time: None,
                parameters: Vec::new(),
                origin_key: None,
                recipe_sha256: "0".repeat(64),
            }])
            .unwrap(),
        ] {
            let directory = tempdir().unwrap();
            let storage_path = directory.path().join("schedule.json");
            write_private_file(&storage_path, &state).unwrap();
            let result = Scheduler::new(
                storage_path,
                Arc::new(SessionManager::new(directory.path().to_path_buf())),
            )
            .await;
            assert!(result.is_err());
        }
    }

    #[tokio::test]
    async fn scheduler_does_not_hot_load_jobs_injected_on_disk() {
        let directory = tempdir().unwrap();
        let storage_path = directory.path().join("schedule.json");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(directory.path().to_path_buf())),
        )
        .await
        .unwrap();
        let recipe = b"title: Injected\ndescription: hi\nprompt: Run safely\n";
        let job = write_stored_job(&storage_path, "injected", recipe);
        persist_stored_jobs(&storage_path, &[job]);

        assert!(scheduler.list_scheduled_jobs().await.is_empty());
    }

    #[tokio::test]
    async fn concurrent_duplicate_adds_publish_exactly_one_job() {
        let directory = tempdir().unwrap();
        let storage_path = directory.path().join("schedule.json");
        let recipe_path = create_test_recipe(directory.path(), "concurrent");
        let scheduler = Scheduler::new(
            storage_path,
            Arc::new(SessionManager::new(directory.path().to_path_buf())),
        )
        .await
        .unwrap();
        let job = ScheduledJob {
            id: "concurrent".to_string(),
            source: recipe_path.to_string_lossy().into_owned(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: Vec::new(),
            origin_key: None,
            recipe_sha256: String::new(),
        };

        let (left, right) = tokio::join!(
            scheduler.add_scheduled_job(job.clone()),
            scheduler.add_scheduled_job(job)
        );

        assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
        assert!(matches!(
            left.err().or_else(|| right.err()),
            Some(SchedulerError::JobIdExists(_))
        ));
        assert_eq!(scheduler.list_scheduled_jobs().await.len(), 1);
    }

    #[tokio::test]
    async fn scheduler_startup_rejects_a_tampered_recipe_snapshot() {
        let directory = tempdir().unwrap();
        let storage_path = directory.path().join("schedule.json");
        let original = b"title: Original\ndescription: hi\nprompt: Run safely\n";
        let job = write_stored_job(&storage_path, "tampered", original);
        persist_stored_jobs(&storage_path, std::slice::from_ref(&job));
        write_schedule_recipe_bytes(
            &scheduled_recipes_dir(&storage_path).join(&job.source),
            b"title: Replacement\ndescription: hi\nprompt: Run something else\n",
        )
        .unwrap();

        let result = Scheduler::new(
            storage_path,
            Arc::new(SessionManager::new(directory.path().to_path_buf())),
        )
        .await;
        assert!(result.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn scheduler_startup_rejects_state_aliases_hardlinks_and_oversized_files() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let recipe = b"title: Test\ndescription: hi\nprompt: Run safely\n";

        let symlink_directory = tempdir().unwrap();
        let symlink_state = symlink_directory.path().join("schedule.json");
        let symlink_target = symlink_directory.path().join("target.json");
        let job = write_stored_job(&symlink_state, "symlinked", recipe);
        persist_stored_jobs(&symlink_target, &[job]);
        symlink(&symlink_target, &symlink_state).unwrap();
        assert!(Scheduler::new(
            symlink_state,
            Arc::new(SessionManager::new(symlink_directory.path().to_path_buf())),
        )
        .await
        .is_err());

        let hardlink_directory = tempdir().unwrap();
        let hardlink_state = hardlink_directory.path().join("schedule.json");
        let hardlink_target = hardlink_directory.path().join("target.json");
        let job = write_stored_job(&hardlink_state, "hardlinked", recipe);
        persist_stored_jobs(&hardlink_target, &[job]);
        fs::hard_link(&hardlink_target, &hardlink_state).unwrap();
        assert!(Scheduler::new(
            hardlink_state,
            Arc::new(SessionManager::new(hardlink_directory.path().to_path_buf())),
        )
        .await
        .is_err());

        let oversized_directory = tempdir().unwrap();
        let oversized_state = oversized_directory.path().join("schedule.json");
        fs::write(&oversized_state, vec![b'x'; MAX_SCHEDULER_STATE_BYTES + 1]).unwrap();
        fs::set_permissions(&oversized_state, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(Scheduler::new(
            oversized_state,
            Arc::new(SessionManager::new(
                oversized_directory.path().to_path_buf()
            )),
        )
        .await
        .is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn scheduler_startup_rejects_hardlinked_recipe_snapshot() {
        let directory = tempdir().unwrap();
        let storage_path = directory.path().join("schedule.json");
        let recipe = b"title: Test\ndescription: hi\nprompt: Run safely\n";
        let job = write_stored_job(&storage_path, "hardlinked-recipe", recipe);
        persist_stored_jobs(&storage_path, std::slice::from_ref(&job));
        let snapshot_path = scheduled_recipes_dir(&storage_path).join(&job.source);
        fs::hard_link(&snapshot_path, directory.path().join("snapshot-copy.yaml")).unwrap();

        let result = Scheduler::new(
            storage_path,
            Arc::new(SessionManager::new(directory.path().to_path_buf())),
        )
        .await;
        assert!(result.is_err());
    }

    #[test]
    fn bounded_recipe_read_rejects_source_that_grew_after_validation() {
        let temp_dir = tempdir().unwrap();
        let source = temp_dir.path().join("source.yaml");
        fs::write(
            &source,
            "title: Valid\ndescription: Initially valid\nprompt: Run safely\n",
        )
        .unwrap();
        let validated = fs::read_to_string(&source).unwrap();
        serde_yaml::from_str::<Recipe>(&validated).unwrap();
        File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_len(MAX_SCHEDULE_RECIPE_BYTES + 1)
            .unwrap();

        let error = read_validated_schedule_recipe(&source).unwrap_err();

        assert_eq!(error.to_string(), "Schedule recipe is invalid");
    }

    #[tokio::test]
    async fn validated_recipe_bytes_are_snapshotted_without_persisting_host_paths() {
        let temp_dir = tempdir().unwrap();
        let canonical_root = temp_dir.path().canonicalize().unwrap();
        let _guard =
            env_lock::lock_env([("GOOSE_PATH_ROOT", Some(canonical_root.to_str().unwrap()))]);
        let trusted_dir = temp_dir.path().join("trusted");
        let replacement_dir = temp_dir.path().join("replacement");
        fs::create_dir_all(&trusted_dir).unwrap();
        fs::create_dir_all(&replacement_dir).unwrap();
        let trusted_source = trusted_dir.join("source.yaml");
        let replacement_source = replacement_dir.join("source.yaml");
        let validated =
            b"title: Validated\ndescription: Original recipe\nprompt: Run safely\n".to_vec();
        let replacement =
            b"title: Replacement\ndescription: Swapped recipe\nprompt: Run something else\n";
        fs::write(&trusted_source, &validated).unwrap();
        serde_yaml::from_slice::<Recipe>(&validated).unwrap();
        fs::write(&replacement_source, replacement).unwrap();

        let storage_path = temp_dir.path().join("schedule.json");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();
        let job = ScheduledJob {
            id: "validated_recipe_copy".to_string(),
            source: replacement_source.to_string_lossy().into_owned(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        scheduler
            .add_scheduled_job_with_recipe(
                job,
                ValidatedScheduleRecipe::new(validated.clone(), trusted_source.clone()),
            )
            .await
            .unwrap();

        let jobs = scheduler.list_scheduled_jobs().await;
        let stored = jobs
            .iter()
            .find(|job| job.id == "validated_recipe_copy")
            .unwrap();
        let snapshot_path = stored_recipe_path(&scheduler.storage_path, &stored.source).unwrap();
        assert_eq!(fs::read(snapshot_path).unwrap(), validated);
        assert!(!stored.source.contains(temp_dir.path().to_str().unwrap()));
        let state =
            read_private_text_file(&scheduler.storage_path, MAX_SCHEDULER_STATE_BYTES).unwrap();
        assert!(!state.contains(trusted_dir.to_str().unwrap()));
        assert!(!state.contains(replacement_dir.to_str().unwrap()));
    }

    #[test]
    fn validated_recipe_copy_rejects_oversized_bytes_without_destination() {
        let temp_dir = tempdir().unwrap();
        let destination = temp_dir.path().join("destination.yaml");
        let oversized = vec![0; (MAX_SCHEDULE_RECIPE_BYTES + 1) as usize];

        let error = write_schedule_recipe_bytes(&destination, &oversized).unwrap_err();

        assert_eq!(error.to_string(), "Schedule recipe is invalid");
        assert!(!destination.exists());
    }

    #[tokio::test]
    async fn schedule_add_rejects_invalid_recipe_before_copying_or_persisting() {
        let temp_dir = tempdir().unwrap();
        let recipe_path = temp_dir.path().join("missing-title.yaml");
        fs::write(
            &recipe_path,
            "description: Missing title\nprompt: Run safely\n",
        )
        .unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();
        let job = ScheduledJob {
            id: "invalid_recipe".to_string(),
            source: recipe_path.to_string_lossy().into_owned(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        let error = scheduler.add_scheduled_job(job).await.unwrap_err();

        assert_eq!(error.to_string(), "Schedule recipe is invalid");
        assert!(scheduler.list_scheduled_jobs().await.is_empty());
        assert!(!temp_dir.path().join("scheduled_recipes").exists());
    }

    #[tokio::test]
    async fn schedule_add_preserves_validated_source_bytes() {
        let temp_dir = tempdir().unwrap();
        let recipe_path = temp_dir.path().join("scalar-spelling.yaml");
        let source = b"title: 12345\ndescription: Preserve source bytes\nprompt: Run {{ count }}\nparameters:\n  - key: count\n    input_type: string\n    requirement: optional\n    default: 1e3\n    description: hi\n";
        fs::write(&recipe_path, source).unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();
        let job = ScheduledJob {
            id: "preserve_source".to_string(),
            source: recipe_path.to_string_lossy().into_owned(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        scheduler.add_scheduled_job(job).await.unwrap();

        let jobs = scheduler.list_scheduled_jobs().await;
        assert_eq!(jobs.len(), 1);
        let snapshot_path = stored_recipe_path(&scheduler.storage_path, &jobs[0].source).unwrap();
        assert_eq!(fs::read(snapshot_path).unwrap(), source);
    }

    #[cfg(unix)]
    #[test]
    fn validated_recipe_copy_makes_existing_destination_owner_private() {
        use std::os::unix::fs::PermissionsExt;

        let temp_dir = tempdir().unwrap();
        let destination = temp_dir.path().join("destination.yaml");
        fs::write(&destination, b"old contents").unwrap();
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o644)).unwrap();

        write_schedule_recipe_bytes(&destination, b"private recipe").unwrap();

        assert_eq!(fs::read(&destination).unwrap(), b"private recipe");
        assert_eq!(
            fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[tokio::test]
    async fn test_update_schedule_rejects_invalid_cron_without_changing_job() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let recipe_path = create_test_recipe(temp_dir.path(), "update_job");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();
        let original_cron = "0 0 0 1 1 *";
        let job = ScheduledJob {
            id: "update_job".to_string(),
            source: recipe_path.to_string_lossy().into_owned(),
            cron: original_cron.to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };
        scheduler.add_scheduled_job(job).await.unwrap();
        let original_uuid = scheduler.jobs.lock().await["update_job"].0;
        let mut cron_scheduler = scheduler.tokio_scheduler.clone();
        let original_tick = cron_scheduler
            .next_tick_for_job(original_uuid)
            .await
            .unwrap();
        assert!(original_tick.is_some());

        for invalid_cron in ["invalid", "0 0 25 * * *", "0 25 * * *"] {
            for _ in 0..2 {
                let error = scheduler
                    .update_schedule("update_job", invalid_cron.to_string())
                    .await
                    .unwrap_err();
                assert!(matches!(error, SchedulerError::CronParseError(_)));
                let jobs = scheduler.list_scheduled_jobs().await;
                assert_eq!(jobs.len(), 1);
                assert_eq!(jobs[0].cron, original_cron);
                assert_eq!(scheduler.jobs.lock().await["update_job"].0, original_uuid);
                assert_eq!(
                    cron_scheduler
                        .next_tick_for_job(original_uuid)
                        .await
                        .unwrap(),
                    original_tick
                );
            }
        }
    }

    #[tokio::test]
    async fn test_job_runs_on_schedule() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", Some("openai")),
            ("GOOSE_MODEL", Some("gpt-4o")),
            ("GOOSE_MODE", Some("approve")),
            ("OPENAI_API_KEY", Some("fake-openai-no-keyring")),
            ("OPENAI_CUSTOM_HEADERS", Some("")),
        ]);
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let recipe_path = create_test_recipe(temp_dir.path(), "scheduled_job");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager.clone())
            .await
            .unwrap();
        let _services =
            StateMachineServices::with_config(crate::agents::StateMachineServicesConfig::new(
                session_manager.clone(),
                crate::config::permission::PermissionManager::instance(),
                Some(scheduler.clone()),
                true,
                crate::agents::GoosePlatform::GooseCli,
            ));

        let job = ScheduledJob {
            id: "scheduled_job".to_string(),
            source: recipe_path.to_string_lossy().to_string(),
            cron: "* * * * * *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        scheduler.add_scheduled_job(job).await.unwrap();
        let (jobs, sessions) = tokio::time::timeout(Duration::from_secs(3), async {
            let mut poll = tokio::time::interval(Duration::from_secs(1));
            loop {
                poll.tick().await;
                let jobs = scheduler.list_scheduled_jobs().await;
                let sessions = session_manager
                    .list_sessions_by_types(&[SessionType::Scheduled])
                    .await
                    .unwrap();
                if jobs[0].last_run.is_some() && !sessions.is_empty() {
                    break (jobs, sessions);
                }
            }
        })
        .await
        .expect("Scheduled job should run and create a session within 3 seconds");

        assert!(jobs[0].last_run.is_some(), "Job should have run");
        assert!(
            !sessions.is_empty(),
            "Scheduled job should create a session"
        );
        assert_eq!(sessions[0].goose_mode, GooseMode::Auto);

        scheduler
            .remove_scheduled_job("scheduled_job")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn run_now_runs_on_the_attached_services_and_releases_the_session() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", Some("openai")),
            ("GOOSE_MODEL", Some("gpt-4o")),
            ("OPENAI_API_KEY", Some("fake-openai-no-keyring")),
            ("OPENAI_BASE_URL", Some("http://127.0.0.1:9")),
            ("OPENAI_CUSTOM_HEADERS", Some("")),
        ]);
        let temp_dir = tempdir().unwrap();
        let recipe_path = create_test_recipe(temp_dir.path(), "run_now_job");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(
            temp_dir.path().join("schedule.json"),
            session_manager.clone(),
        )
        .await
        .unwrap();
        let job = ScheduledJob {
            id: "run_now_job".to_string(),
            source: recipe_path.to_string_lossy().to_string(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };
        scheduler.add_scheduled_job(job).await.unwrap();

        let error = scheduler.run_now("run_now_job").await.unwrap_err();
        assert_eq!(error.to_string(), "Scheduler operation failed");

        let services =
            StateMachineServices::with_config(crate::agents::StateMachineServicesConfig::new(
                session_manager.clone(),
                crate::config::permission::PermissionManager::instance(),
                Some(scheduler.clone()),
                true,
                crate::agents::GoosePlatform::GooseCli,
            ));
        let _ = scheduler.run_now("run_now_job").await;

        let sessions = session_manager
            .list_sessions_by_types(&[SessionType::Scheduled])
            .await
            .unwrap();
        assert_eq!(sessions.len(), 1);
        assert!(
            !services.tracks_confirmations_for(&sessions[0].id),
            "a finished job releases its session"
        );
    }

    #[tokio::test]
    async fn test_scheduled_run_uses_recipe_model_settings() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", Some("openai")),
            ("GOOSE_MODEL", Some("gpt-4o")),
            ("OPENAI_API_KEY", Some("fake-openai-no-keyring")),
            ("OPENAI_BASE_URL", Some("http://127.0.0.1:9")),
            ("OPENAI_CUSTOM_HEADERS", Some("")),
        ]);
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let recipe_path = temp_dir.path().join("recipe_settings.yaml");
        fs::write(
            &recipe_path,
            "title: recipe_settings\ndescription: Recipe with model settings\nprompt: test\nsettings:\n  goose_model: gpt-4o-mini\n  temperature: 0.3\n",
        )
        .unwrap();
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager.clone())
            .await
            .unwrap();
        let _services =
            StateMachineServices::with_config(crate::agents::StateMachineServicesConfig::new(
                session_manager.clone(),
                crate::config::permission::PermissionManager::instance(),
                Some(scheduler.clone()),
                true,
                crate::agents::GoosePlatform::GooseCli,
            ));

        let job = ScheduledJob {
            id: "recipe_settings_job".to_string(),
            source: recipe_path.to_string_lossy().to_string(),
            cron: "* * * * * *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        scheduler.add_scheduled_job(job).await.unwrap();
        let model_config = tokio::time::timeout(Duration::from_secs(10), async {
            let mut poll = tokio::time::interval(Duration::from_millis(200));
            loop {
                poll.tick().await;
                let model_config = session_manager
                    .list_sessions_by_types(&[SessionType::Scheduled])
                    .await
                    .unwrap()
                    .into_iter()
                    .find_map(|session| session.model_config);
                if let Some(model_config) = model_config {
                    break model_config;
                }
            }
        })
        .await
        .expect("Scheduled job should create a session with a model config within 10 seconds");

        assert_eq!(model_config.model_name, "gpt-4o-mini");
        assert_eq!(model_config.temperature, Some(0.3));
        scheduler
            .remove_scheduled_job("recipe_settings_job")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn test_paused_job_does_not_run() {
        let _guard = env_lock::lock_env([
            ("GOOSE_PROVIDER", Some("openai")),
            ("GOOSE_MODEL", Some("gpt-4o")),
            ("OPENAI_API_KEY", Some("fake-openai-no-keyring")),
            ("OPENAI_CUSTOM_HEADERS", Some("")),
        ]);
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let recipe_path = create_test_recipe(temp_dir.path(), "paused_job");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();

        let job = ScheduledJob {
            id: "paused_job".to_string(),
            source: recipe_path.to_string_lossy().to_string(),
            cron: "* * * * * *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        scheduler.add_scheduled_job(job).await.unwrap();
        scheduler.pause_schedule("paused_job").await.unwrap();
        sleep(Duration::from_millis(1500)).await;

        let jobs = scheduler.list_scheduled_jobs().await;
        assert!(jobs[0].last_run.is_none(), "Paused job should not run");
    }

    #[tokio::test]
    async fn removing_schedule_keeps_original_and_deletes_private_snapshot() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let recipe_path = create_test_recipe(temp_dir.path(), "recipe_removal_flag_job");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();

        let job = ScheduledJob {
            id: "recipe_removal_flag_job".to_string(),
            source: recipe_path.to_string_lossy().to_string(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        scheduler.add_scheduled_job(job).await.unwrap();
        let stored = scheduler.list_scheduled_jobs().await.pop().unwrap();
        let snapshot_path = stored_recipe_path(&scheduler.storage_path, &stored.source).unwrap();
        assert!(snapshot_path.exists());
        scheduler
            .remove_scheduled_job("recipe_removal_flag_job")
            .await
            .unwrap();
        assert!(
            recipe_path.exists(),
            "removing a schedule must never delete the user's source recipe"
        );
        assert!(!snapshot_path.exists());
    }

    #[tokio::test]
    async fn test_kill_running_job_clears_state_and_persists() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let recipe_path = create_test_recipe(temp_dir.path(), "running_job");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path.clone(), session_manager)
            .await
            .unwrap();

        let job = ScheduledJob {
            id: "running_job".to_string(),
            source: recipe_path.to_string_lossy().to_string(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        scheduler.add_scheduled_job(job).await.unwrap();
        {
            let mut jobs_guard = scheduler.jobs.lock().await;
            let (_, job) = jobs_guard.get_mut("running_job").unwrap();
            job.currently_running = true;
            job.current_session_id = Some("session-id".to_string());
            job.process_start_time = Some(Utc::now());
        }
        {
            let mut tasks = scheduler.running_tasks.lock().await;
            tasks.insert("running_job".to_string(), CancellationToken::new());
        }
        persist_jobs(&storage_path, &scheduler.jobs).await.unwrap();

        scheduler.kill_running_job("running_job").await.unwrap();

        let jobs = scheduler.list_scheduled_jobs().await;
        let killed_job = jobs.iter().find(|job| job.id == "running_job").unwrap();
        assert!(!killed_job.currently_running);
        assert!(killed_job.current_session_id.is_none());
        assert!(killed_job.process_start_time.is_none());
        assert!(scheduler.running_tasks.lock().await.is_empty());

        let persisted_jobs: Vec<ScheduledJob> =
            serde_json::from_str(&fs::read_to_string(storage_path).unwrap()).unwrap();
        let persisted_job = persisted_jobs
            .iter()
            .find(|job| job.id == "running_job")
            .unwrap();
        assert!(!persisted_job.currently_running);
        assert!(persisted_job.current_session_id.is_none());
        assert!(persisted_job.process_start_time.is_none());
    }

    #[tokio::test]
    async fn test_load_jobs_from_storage_clears_stale_running_state() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let recipe_path = create_test_recipe(temp_dir.path(), "stale_running_job");
        let stored_source = "stale-running.yaml";
        let recipe_bytes = fs::read(&recipe_path).unwrap();
        write_schedule_recipe_bytes(
            &scheduled_recipes_dir(&storage_path).join(stored_source),
            &recipe_bytes,
        )
        .unwrap();
        let started_at = Utc::now();
        let stale_job = ScheduledJob {
            id: "stale_running_job".to_string(),
            source: stored_source.to_string(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: true,
            paused: false,
            current_session_id: Some("stale-session-id".to_string()),
            process_start_time: Some(started_at),
            parameters: vec![],
            origin_key: None,
            recipe_sha256: recipe_sha256(&recipe_bytes),
        };
        write_private_file(
            &storage_path,
            &serde_json::to_string_pretty(&vec![stale_job]).unwrap(),
        )
        .unwrap();

        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path.clone(), session_manager)
            .await
            .unwrap();

        let jobs = scheduler.list_scheduled_jobs().await;
        let loaded_job = jobs
            .iter()
            .find(|job| job.id == "stale_running_job")
            .unwrap();
        assert!(!loaded_job.currently_running);
        assert!(loaded_job.current_session_id.is_none());
        assert!(loaded_job.process_start_time.is_none());

        let persisted_jobs: Vec<ScheduledJob> =
            serde_json::from_str(&fs::read_to_string(storage_path).unwrap()).unwrap();
        let persisted_job = persisted_jobs
            .iter()
            .find(|job| job.id == "stale_running_job")
            .unwrap();
        assert!(!persisted_job.currently_running);
        assert!(persisted_job.current_session_id.is_none());
        assert!(persisted_job.process_start_time.is_none());
    }

    #[tokio::test]
    async fn test_job_with_no_prompt_is_rejected_at_add_time() {
        let temp_dir = tempdir().unwrap();
        let recipe_path = temp_dir.path().join("no_prompt.yaml");
        fs::write(
            &recipe_path,
            "title: missing\ndescription: no prompt or instructions\n",
        )
        .unwrap();

        let storage_path = temp_dir.path().join("schedule.json");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();

        let job = ScheduledJob {
            id: "no_prompt_job".to_string(),
            source: recipe_path.to_string_lossy().to_string(),
            cron: "* * * * * *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            parameters: vec![],
            origin_key: None,
            recipe_sha256: String::new(),
        };

        let error = scheduler.add_scheduled_job(job).await.unwrap_err();

        assert_eq!(error.to_string(), "Schedule recipe is invalid");
        assert!(scheduler.list_scheduled_jobs().await.is_empty());
        assert!(!temp_dir.path().join("scheduled_recipes").exists());
    }
}
