pub mod permission_inspector;

use crate::conversation::message::ToolRequest;
pub use oi_kit_providers::permission::{Permission, PermissionConfirmation};
use serde::{Deserialize, Serialize};

pub mod permission_confirmation {
    pub use oi_kit_providers::permission::PrincipalType;
}
pub use permission_inspector::PermissionInspector;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionCheckResult {
    pub approved: Vec<ToolRequest>,
    pub needs_approval: Vec<ToolRequest>,
    pub denied: Vec<ToolRequest>,
}
