use super::api_client::TlsConfig;
use anyhow::Result;
use futures::future::BoxFuture;
pub use oi_kit_providers::conversation::token_usage::{
    CostSource, DraftStats, ProviderStats, ProviderUsage, Usage,
};
use serde::{Deserialize, Serialize};

pub use oi_kit_providers::api_client::{
    DEFAULT_CONNECT_TIMEOUT_SECS, DEFAULT_PROVIDER_TIMEOUT_SECS,
};

use crate::config::ExtensionConfig;
use crate::providers::external_agent_authentication::ExternalAgentAuthenticationSession;

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalAgentAuthentication {
    BrowserLoopback,
    AgentManaged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderExecutionRoute {
    NativeModel,
    ExternalAgent,
}

#[derive(Clone, Default)]
pub struct ManagedRuntimePreparation {
    pub(crate) context: ProviderCreationContext,
}

impl ManagedRuntimePreparation {
    pub fn with_authentication(
        authentication: Arc<dyn ExternalAgentAuthenticationSession>,
    ) -> Self {
        Self {
            context: ProviderCreationContext::with_external_agent_authentication(Some(
                authentication,
            )),
        }
    }

    pub fn authentication(&self) -> Option<Arc<dyn ExternalAgentAuthenticationSession>> {
        self.context.external_agent_authentication()
    }
}

#[derive(Clone, Default)]
pub struct ProviderCreationContext {
    pub(crate) process: Arc<crate::acp::SharedAcpProcess>,
    external_agent_authentication: Option<Arc<dyn ExternalAgentAuthenticationSession>>,
}

impl ProviderCreationContext {
    pub fn with_external_agent_authentication(
        authentication: Option<Arc<dyn ExternalAgentAuthenticationSession>>,
    ) -> Self {
        Self {
            external_agent_authentication: authentication,
            ..Self::default()
        }
    }

    pub fn external_agent_authentication(
        &self,
    ) -> Option<Arc<dyn ExternalAgentAuthenticationSession>> {
        self.external_agent_authentication.clone()
    }
}

#[derive(Clone, Copy)]
pub struct ManagedRuntimeProvider {
    pub executable: &'static str,
    pub authentication: ExternalAgentAuthentication,
    pub prepare: Option<fn(&Path) -> Result<ManagedRuntimePreparation>>,
}

impl ManagedRuntimeProvider {
    pub const fn new(
        executable: &'static str,
        authentication: ExternalAgentAuthentication,
    ) -> Self {
        Self {
            executable,
            authentication,
            prepare: None,
        }
    }

    pub const fn with_prepare(
        mut self,
        prepare: fn(&Path) -> Result<ManagedRuntimePreparation>,
    ) -> Self {
        self.prepare = Some(prepare);
        self
    }

    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            !self.executable.trim().is_empty(),
            "Managed Runtime Provider requires a packaged executable"
        );
        anyhow::ensure!(
            self.authentication != ExternalAgentAuthentication::AgentManaged,
            "Praxis Runtime does not support Agent-managed persistent authentication"
        );
        if self.authentication == ExternalAgentAuthentication::BrowserLoopback {
            anyhow::ensure!(
                self.prepare.is_some(),
                "Browser-loopback authentication requires Runtime preparation"
            );
        }
        Ok(())
    }
}

pub use oi_kit_providers::base::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderType {
    Preferred,
    Builtin,
    Declarative,
    Custom,
}

pub(crate) fn current_working_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub trait ProviderDef: ProviderDescriptor + Send + Sync {
    type Provider: Provider + 'static;

    /// Instances hold a remote session or are built from one session's
    /// extensions and working directory, so they cannot be shared.
    const SESSION_BOUND: bool = false;

    /// Selects whether Goose drives a native model or delegates the complete
    /// context and tool loop to an external Agent process.
    const EXECUTION_ROUTE: ProviderExecutionRoute = ProviderExecutionRoute::NativeModel;

    /// Declares that this external Agent Provider can run in the locked Praxis
    /// Runtime image, including its executable and authentication ownership.
    const MANAGED_RUNTIME: Option<ManagedRuntimeProvider> = None;

    fn from_env(
        extensions: Vec<ExtensionConfig>,
        tls_config: Option<TlsConfig>,
    ) -> BoxFuture<'static, Result<Self::Provider>>
    where
        Self: Sized;

    fn from_env_with_working_dir(
        extensions: Vec<ExtensionConfig>,
        _working_dir: PathBuf,
        tls_config: Option<TlsConfig>,
    ) -> BoxFuture<'static, Result<Self::Provider>>
    where
        Self: Sized,
    {
        Self::from_env(extensions, tls_config)
    }

    fn from_env_with_working_dir_and_context(
        extensions: Vec<ExtensionConfig>,
        working_dir: PathBuf,
        tls_config: Option<TlsConfig>,
        _context: ProviderCreationContext,
    ) -> BoxFuture<'static, Result<Self::Provider>>
    where
        Self: Sized,
    {
        Self::from_env_with_working_dir(extensions, working_dir, tls_config)
    }

    fn from_env_with_default_model(
        extensions: Vec<ExtensionConfig>,
        tls_config: Option<TlsConfig>,
    ) -> BoxFuture<'static, Result<Self::Provider>>
    where
        Self: Sized,
    {
        Self::from_env(extensions, tls_config)
    }
}
