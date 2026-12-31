//! The screen is an explicitly enabled, non-persistent channel. Authentication
//! and device revocation apply to every frame and every input request.
use super::{
    Api,
    auth::{Transport, authenticate},
};
use anyhow::{Result, ensure};
use aster_protocol::{Role, ScreenReply, ScreenRequest};
use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use std::sync::Arc;
use tokio::sync::Semaphore;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Sharing {
    enabled: bool,
    allow_control: bool,
    allow_maintainers: bool,
}

pub(super) struct Desktop {
    policy: Sharing,
    busy: Arc<Semaphore>,
}

impl Desktop {
    pub(super) fn new(policy: Sharing) -> Result<Self> {
        ensure!(
            policy.enabled || !(policy.allow_control || policy.allow_maintainers),
            "enable desktop sharing before enabling control or maintainers"
        );
        ensure!(
            !policy.enabled || cfg!(any(target_os = "linux", target_os = "windows")),
            "desktop sharing requires Linux X11 or Windows"
        );
        Ok(Self {
            policy,
            busy: Arc::new(Semaphore::new(1)),
        })
    }

    fn permits(&self, role: Role, request: &ScreenRequest) -> bool {
        let allowed =
            role == Role::Admin || (role == Role::Maintainer && self.policy.allow_maintainers);
        allowed
            && match request {
                ScreenRequest::Status => true,
                ScreenRequest::Frame { .. } => self.policy.enabled,
                _ => self.policy.enabled && self.policy.allow_control,
            }
    }
}

pub(super) async fn serve(
    State(api): State<Arc<Api>>,
    transport: Option<Extension<Transport>>,
    headers: HeaderMap,
    Json(request): Json<ScreenRequest>,
) -> Result<Json<ScreenReply>, StatusCode> {
    let transport = transport.as_ref().map(|t| &t.0);
    let (actor, _) = authenticate(&api, transport, &headers).await?;
    if !api.desktop.permits(actor.role, &request) {
        return Err(StatusCode::FORBIDDEN);
    }
    let policy = api.desktop.policy;
    if matches!(request, ScreenRequest::Status) && !policy.enabled {
        return Ok(Json(ScreenReply::Status {
            enabled: false,
            control: false,
            platform: String::new(),
        }));
    }
    let permit = api
        .desktop
        .busy
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let reply: ScreenReply = tokio::task::spawn_blocking(move || {
        let _guard = permit;
        #[cfg(target_os = "linux")]
        {
            x11::run(request, policy.allow_control)
        }
        #[cfg(target_os = "windows")]
        {
            windows::run(request, policy.allow_control)
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = request;
            Err(anyhow::anyhow!("unsupported desktop"))
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::BAD_REQUEST)?;
    // Do not deliver a captured image to a device revoked while encoding.
    if actor.role != Role::Admin && authenticate(&api, transport, &headers).await?.0 != actor {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(Json(reply))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::ScreenKey;
    #[test]
    fn viewing_and_input_are_separate_explicit_grants() {
        let frame = ScreenRequest::Frame {
            max_width: 1024,
            quality: 70,
        };
        let key = ScreenRequest::Key {
            key: ScreenKey::Enter,
        };
        let off = Desktop::new(Sharing::default()).unwrap();
        assert!(off.permits(Role::Admin, &ScreenRequest::Status));
        assert!(!off.permits(Role::Admin, &frame));
        assert!(!off.permits(Role::Admin, &key));
        assert!(
            Desktop::new(Sharing {
                allow_control: true,
                ..Sharing::default()
            })
            .is_err()
        );
        #[cfg(target_os = "linux")]
        {
            let mut view = Desktop::new(Sharing {
                enabled: true,
                ..Sharing::default()
            })
            .unwrap();
            assert!(view.permits(Role::Admin, &frame));
            assert!(!view.permits(Role::Maintainer, &frame));
            assert!(!view.permits(Role::Admin, &key));
            view.policy.allow_control = true;
            view.policy.allow_maintainers = true;
            assert!(view.permits(Role::Maintainer, &key));
            for role in [Role::Viewer, Role::Operator, Role::Reviewer] {
                assert!(!view.permits(role, &frame));
                assert!(!view.permits(role, &key));
            }
        }
    }
}
