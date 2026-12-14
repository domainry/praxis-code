use goose_acp_types::custom_requests::{
    CreateScheduleRequest, CreateScheduleResponse, DeleteScheduleRequest, EmptyResponse,
    InspectRunningJobRequest, InspectRunningJobResponse, KillRunningJobRequest,
    KillRunningJobResponse, ListScheduleSessionsRequest, ListScheduleSessionsResponse,
    ListSchedulesRequest, ListSchedulesResponse, PauseScheduleRequest, RunScheduleNowRequest,
    RunScheduleNowResponse, RunScheduleNowStatus, ScheduledJobDto, UnpauseScheduleRequest,
    UpdateScheduleRequest, UpdateScheduleResponse,
};

use super::{build_session_info, AcpConnection, ResultExt};
use crate::recipe::validate_recipe::{validate_recipe_for_scheduling, RecipeFileFormat};
use crate::recipe::Recipe;
use crate::scheduler::{ScheduledJob, SchedulerError, ValidatedScheduleRecipe};
use crate::scheduler_trait::SchedulerTrait;
use std::sync::Arc;

fn validate_schedule_id(id: &str) -> Result<(), agent_client_protocol::Error> {
    if !crate::scheduler::validate_schedule_id(id) {
        return Err(agent_client_protocol::Error::invalid_params().data(
            "Schedule name must be 1-128 ASCII characters using only letters, numbers, spaces, hyphens, or underscores",
        ));
    }

    Ok(())
}

fn validate_schedule_recipe(recipe: &Recipe) -> Result<String, agent_client_protocol::Error> {
    let recipe_yaml = recipe
        .to_yaml()
        .map_err(|_| agent_client_protocol::Error::invalid_params().data("Recipe is invalid"))?;

    validate_recipe_for_scheduling(&recipe_yaml, None, RecipeFileFormat::Yaml)
        .map_err(|_| agent_client_protocol::Error::invalid_params().data("Recipe is invalid"))?;

    Ok(recipe_yaml)
}

fn schedule_not_found_or_internal(error: SchedulerError) -> agent_client_protocol::Error {
    match error {
        SchedulerError::JobNotFound(_) => agent_client_protocol::Error::resource_not_found(None),
        _ => agent_client_protocol::Error::internal_error().data("Scheduler operation failed"),
    }
}

fn create_schedule_error(error: SchedulerError) -> agent_client_protocol::Error {
    match error {
        SchedulerError::CronParseError(_) => {
            agent_client_protocol::Error::invalid_params().data("Cron expression is invalid")
        }
        SchedulerError::RecipeLoadError(_) => {
            agent_client_protocol::Error::invalid_params().data("Schedule recipe is invalid")
        }
        SchedulerError::ScheduleValidationError(_) => {
            agent_client_protocol::Error::invalid_params().data("Schedule definition is invalid")
        }
        SchedulerError::JobIdExists(_) => {
            agent_client_protocol::Error::invalid_params().data("Schedule already exists")
        }
        _ => agent_client_protocol::Error::internal_error().data("Schedule could not be created"),
    }
}

fn schedule_state_error(error: SchedulerError) -> agent_client_protocol::Error {
    match error {
        SchedulerError::JobNotFound(_) => agent_client_protocol::Error::resource_not_found(None),
        SchedulerError::JobAlreadyRunning
        | SchedulerError::JobRunning
        | SchedulerError::JobNotRunning => agent_client_protocol::Error::invalid_params()
            .data("Schedule state does not allow this operation"),
        _ => agent_client_protocol::Error::internal_error().data("Scheduler operation failed"),
    }
}

fn update_schedule_error(error: SchedulerError) -> agent_client_protocol::Error {
    match error {
        SchedulerError::JobNotFound(_) => agent_client_protocol::Error::resource_not_found(None),
        SchedulerError::JobRunning => agent_client_protocol::Error::invalid_params()
            .data("Schedule state does not allow this operation"),
        SchedulerError::CronParseError(_) => {
            agent_client_protocol::Error::invalid_params().data("Cron expression is invalid")
        }
        _ => agent_client_protocol::Error::internal_error().data("Schedule could not be updated"),
    }
}

fn run_schedule_now_error(
    error: SchedulerError,
) -> Result<RunScheduleNowResponse, agent_client_protocol::Error> {
    match error {
        SchedulerError::JobNotFound(_) => {
            Err(agent_client_protocol::Error::resource_not_found(None))
        }
        SchedulerError::JobCancelled => Ok(RunScheduleNowResponse {
            status: RunScheduleNowStatus::Cancelled,
            session_id: None,
        }),
        SchedulerError::JobAlreadyRunning => Err(agent_client_protocol::Error::invalid_params()
            .data("Schedule state does not allow this operation")),
        _ => Err(agent_client_protocol::Error::internal_error().data("Schedule execution failed")),
    }
}

fn scheduled_job_to_dto(job: ScheduledJob) -> ScheduledJobDto {
    ScheduledJobDto {
        id: job.id,
        source: job.source,
        cron: job.cron,
        last_run: job.last_run.map(|value| value.to_rfc3339()),
        currently_running: job.currently_running,
        paused: job.paused,
        current_session_id: job.current_session_id,
        job_start_time: job.process_start_time.map(|value| value.to_rfc3339()),
    }
}

impl AcpConnection {
    pub(super) fn require_scheduler(
        &self,
    ) -> Result<Arc<dyn SchedulerTrait>, agent_client_protocol::Error> {
        self.services.scheduler.clone().ok_or_else(|| {
            agent_client_protocol::Error::method_not_found()
                .data("Scheduled recipe execution is not enabled")
        })
    }

    pub(super) async fn on_list_schedules(
        &self,
        _req: ListSchedulesRequest,
    ) -> Result<ListSchedulesResponse, agent_client_protocol::Error> {
        let jobs = self
            .require_scheduler()?
            .list_scheduled_jobs()
            .await
            .into_iter()
            .map(scheduled_job_to_dto)
            .collect();

        Ok(ListSchedulesResponse { jobs })
    }

    pub(super) async fn on_list_schedule_sessions(
        &self,
        req: ListScheduleSessionsRequest,
    ) -> Result<ListScheduleSessionsResponse, agent_client_protocol::Error> {
        let sessions = self
            .require_scheduler()?
            .sessions(&req.schedule_id, req.limit)
            .await
            .internal_err_ctx("Failed to fetch schedule sessions")?
            .into_iter()
            .map(|(_, session)| build_session_info(session))
            .collect();

        Ok(ListScheduleSessionsResponse { sessions })
    }

    pub(super) async fn on_create_schedule(
        &self,
        req: CreateScheduleRequest,
    ) -> Result<CreateScheduleResponse, agent_client_protocol::Error> {
        let scheduler = self.require_scheduler()?;
        let id = req.id.trim().to_string();
        validate_schedule_id(&id)?;

        let recipe = Recipe::try_from(req.recipe).map_err(|_| {
            agent_client_protocol::Error::invalid_params().data("Recipe is invalid")
        })?;

        if recipe.check_for_security_warnings() {
            return Err(agent_client_protocol::Error::invalid_params().data(
                "This recipe contains hidden characters that could be malicious. Please remove them before trying to save.",
            ));
        }
        let yaml_content = validate_schedule_recipe(&recipe)?;
        let recipe_source = format!("{id}.yaml");

        let job = ScheduledJob {
            id: id.clone(),
            source: recipe_source.clone(),
            cron: req.cron,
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
                ValidatedScheduleRecipe::new(yaml_content.into_bytes(), recipe_source.into()),
            )
            .await
            .map_err(create_schedule_error)?;

        let job = scheduler
            .list_scheduled_jobs()
            .await
            .into_iter()
            .find(|job| job.id == id)
            .ok_or_else(|| {
                agent_client_protocol::Error::internal_error()
                    .data("Schedule not found after creation")
            })?;

        Ok(CreateScheduleResponse {
            job: scheduled_job_to_dto(job),
        })
    }

    pub(super) async fn on_delete_schedule(
        &self,
        req: DeleteScheduleRequest,
    ) -> Result<EmptyResponse, agent_client_protocol::Error> {
        self.require_scheduler()?
            .remove_scheduled_job(&req.schedule_id)
            .await
            .map_err(schedule_not_found_or_internal)?;

        Ok(EmptyResponse {})
    }

    pub(super) async fn on_pause_schedule(
        &self,
        req: PauseScheduleRequest,
    ) -> Result<EmptyResponse, agent_client_protocol::Error> {
        self.require_scheduler()?
            .pause_schedule(&req.schedule_id)
            .await
            .map_err(schedule_state_error)?;

        Ok(EmptyResponse {})
    }

    pub(super) async fn on_unpause_schedule(
        &self,
        req: UnpauseScheduleRequest,
    ) -> Result<EmptyResponse, agent_client_protocol::Error> {
        self.require_scheduler()?
            .unpause_schedule(&req.schedule_id)
            .await
            .map_err(schedule_not_found_or_internal)?;

        Ok(EmptyResponse {})
    }

    pub(super) async fn on_update_schedule(
        &self,
        req: UpdateScheduleRequest,
    ) -> Result<UpdateScheduleResponse, agent_client_protocol::Error> {
        let schedule_id = req.schedule_id;
        let cron = req.cron;
        let scheduler = self.require_scheduler()?;
        scheduler
            .update_schedule(&schedule_id, cron)
            .await
            .map_err(update_schedule_error)?;

        let job = scheduler
            .list_scheduled_jobs()
            .await
            .into_iter()
            .find(|job| job.id == schedule_id)
            .ok_or_else(|| {
                agent_client_protocol::Error::internal_error()
                    .data("Schedule not found after update")
            })?;

        Ok(UpdateScheduleResponse {
            job: scheduled_job_to_dto(job),
        })
    }

    pub(super) async fn on_run_schedule_now(
        &self,
        req: RunScheduleNowRequest,
    ) -> Result<RunScheduleNowResponse, agent_client_protocol::Error> {
        match self.require_scheduler()?.run_now(&req.schedule_id).await {
            Ok(session_id) => Ok(RunScheduleNowResponse {
                status: RunScheduleNowStatus::Completed,
                session_id: Some(session_id),
            }),
            Err(error) => run_schedule_now_error(error),
        }
    }

    pub(super) async fn on_kill_running_job(
        &self,
        req: KillRunningJobRequest,
    ) -> Result<KillRunningJobResponse, agent_client_protocol::Error> {
        self.require_scheduler()?
            .kill_running_job(&req.job_id)
            .await
            .map_err(schedule_state_error)?;

        Ok(KillRunningJobResponse {
            message: "Running schedule was stopped".to_string(),
        })
    }

    pub(super) async fn on_inspect_running_job(
        &self,
        req: InspectRunningJobRequest,
    ) -> Result<InspectRunningJobResponse, agent_client_protocol::Error> {
        let job = self
            .require_scheduler()?
            .list_scheduled_jobs()
            .await
            .into_iter()
            .find(|job| job.id == req.job_id)
            .ok_or_else(|| agent_client_protocol::Error::resource_not_found(None))?;

        if !job.currently_running {
            return Ok(InspectRunningJobResponse::default());
        }

        let running_duration_seconds = job.process_start_time.map(|start_time| {
            chrono::Utc::now()
                .signed_duration_since(start_time)
                .num_seconds()
        });

        Ok(InspectRunningJobResponse {
            running: true,
            session_id: job.current_session_id,
            job_start_time: job.process_start_time.map(|value| value.to_rfc3339()),
            running_duration_seconds,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::server::AcpBuiltinSelection;
    use crate::acp::server_factory::{AcpServer, AcpServerFactoryConfig};
    use crate::agents::GoosePlatform;
    use crate::scheduler::get_default_scheduled_recipes_dir;
    use goose_acp_types::custom_requests::{ListRecipesRequest, ScheduleRecipeRequest};
    use serial_test::serial;

    fn assert_scheduler_disabled(error: agent_client_protocol::Error) {
        assert_eq!(
            error.code,
            agent_client_protocol::Error::method_not_found().code
        );
        assert_eq!(
            error.data.as_ref().and_then(serde_json::Value::as_str),
            Some("Scheduled recipe execution is not enabled")
        );
    }

    #[cfg(feature = "scheduler")]
    fn create_schedule_request(id: &str, prompt: &str) -> CreateScheduleRequest {
        let recipe = Recipe::builder()
            .title(format!("{id} recipe"))
            .description("Schedule overwrite regression test")
            .prompt(prompt)
            .build()
            .unwrap();

        CreateScheduleRequest {
            id: id.to_string(),
            recipe: recipe.try_into().unwrap(),
            cron: "0 0 0 * * *".to_string(),
        }
    }

    #[cfg(feature = "scheduler")]
    #[tokio::test]
    #[serial]
    async fn duplicate_schedule_does_not_overwrite_existing_recipe() {
        let root = tempfile::tempdir().unwrap();
        let canonical_root = root.path().canonicalize().unwrap();
        let _guard = env_lock::lock_env([
            ("GOOSE_DISABLE_KEYRING", Some("true")),
            ("GOOSE_PATH_ROOT", canonical_root.to_str()),
        ]);
        let server = AcpServer::new(AcpServerFactoryConfig {
            builtins: AcpBuiltinSelection::default(),
            config_dir: root.path().join("config"),
            goose_platform: GoosePlatform::GooseCli,
            additional_source_roots: Vec::new(),
            session_cwd: None,
            enable_scheduler: true,
            message_admission: None,
            provider_creation_context: Default::default(),
        });
        let connection = server.create_connection().await.unwrap();

        let created = connection
            .on_create_schedule(create_schedule_request("nightly", "original prompt"))
            .await
            .unwrap();
        let recipe_path = get_default_scheduled_recipes_dir()
            .unwrap()
            .join(created.job.source);
        let original_recipe = std::fs::read(&recipe_path).unwrap();

        let error = connection
            .on_create_schedule(create_schedule_request("nightly", "replacement prompt"))
            .await
            .expect_err("duplicate schedule must be rejected");

        assert_eq!(
            error.code,
            agent_client_protocol::Error::invalid_params().code
        );
        assert_eq!(std::fs::read(recipe_path).unwrap(), original_recipe);
    }

    #[tokio::test]
    #[serial]
    async fn disabled_scheduler_rejects_schedule_operations_without_recipe_writes() {
        let root = tempfile::tempdir().unwrap();
        let canonical_root = root.path().canonicalize().unwrap();
        let _guard = env_lock::lock_env([
            ("GOOSE_DISABLE_KEYRING", Some("true")),
            ("GOOSE_PATH_ROOT", canonical_root.to_str()),
        ]);
        let server = AcpServer::new(AcpServerFactoryConfig {
            builtins: AcpBuiltinSelection::default(),
            config_dir: root.path().join("config"),
            goose_platform: GoosePlatform::GooseCli,
            additional_source_roots: Vec::new(),
            session_cwd: None,
            enable_scheduler: false,
            message_admission: None,
            provider_creation_context: Default::default(),
        });
        let connection = server.create_connection().await.unwrap();

        let list_error = connection
            .on_list_schedules(ListSchedulesRequest {})
            .await
            .expect_err("schedule listing must be unsupported");
        assert_scheduler_disabled(list_error);

        connection
            .on_list_recipes(ListRecipesRequest {})
            .await
            .expect("recipe listing must remain available");

        let create_error = connection
            .on_create_schedule(CreateScheduleRequest {
                id: "nightly".to_string(),
                recipe: Default::default(),
                cron: "0 0 0 * * *".to_string(),
            })
            .await
            .expect_err("schedule creation must be unsupported");
        assert_scheduler_disabled(create_error);
        assert!(!get_default_scheduled_recipes_dir()
            .unwrap()
            .join("nightly.yaml")
            .exists());

        let schedule_recipe_error = connection
            .on_schedule_recipe(ScheduleRecipeRequest {
                id: "missing-recipe".to_string(),
                cron_schedule: Some("0 0 0 * * *".to_string()),
            })
            .await
            .expect_err("recipe scheduling must be unsupported");
        assert_scheduler_disabled(schedule_recipe_error);
    }
}
