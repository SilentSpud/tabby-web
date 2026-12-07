//! Admin operations shared by the web admin zone and the CLI (plan §3.7), so the two can't drift.
//!
//! Every mutating call takes an [`Actor`](crate::audit::Actor) and writes its audit entry in the same transaction.
//! Callers check that the actor may reach the admin at all (`Actor::web` refuses non-staff); the services check the
//! finer rules, such as staff changes needing a superuser.
mod duplicates;
mod gateways;
mod roles;
mod users;

#[cfg(test)]
mod tests;

use serde::Serialize;

pub use duplicates::{
    DuplicatePair, DuplicateReason, EMAIL_INDEX, EmailCollision, EmailIndexStatus, MergeReport, MovedConfig,
    create_email_index, email_index_status, find_duplicates, merge_users,
};
pub use gateways::{
    GatewayInfo, GatewayPatch, NewGateway, ProbeResult, add_gateway, edit_gateway, get_gateway, list_gateways,
    probe_gateway, remove_gateway,
};
pub use roles::{
    UserRoles, add_role, add_role_rule, edit_role, grant_role, list_roles, preview_rule, remove_role, remove_role_rule,
    revoke_role, user_roles, user_roles_with,
};
pub use users::{
    ConfigInfo, SocialLink, UserDetail, UserFilter, UserPatch, UserSummary, delete_config, delete_user, find_user,
    get_user, list_configs, list_social, list_users, regenerate_token, unlink_social, update_user,
};

pub const DEFAULT_PER_PAGE: u64 = 50;
pub const MAX_PER_PAGE: u64 = 500;

/// 1-based page number and size, clamped to sane bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRequest {
    page: u64,
    per_page: u64,
}

impl PageRequest {
    pub fn new(page: u64, per_page: u64) -> Self {
        PageRequest { page: page.max(1), per_page: per_page.clamp(1, MAX_PER_PAGE) }
    }

    pub fn page(&self) -> u64 {
        self.page
    }

    pub fn per_page(&self) -> u64 {
        self.per_page
    }

    pub fn offset(&self) -> u64 {
        (self.page - 1) * self.per_page
    }
}

impl Default for PageRequest {
    fn default() -> Self {
        PageRequest::new(1, DEFAULT_PER_PAGE)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, total: u64, req: PageRequest) -> Self {
        Page { items, total, page: req.page, per_page: req.per_page }
    }

    pub fn pages(&self) -> u64 {
        self.total.div_ceil(self.per_page).max(1)
    }
}
