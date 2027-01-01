use super::Api;
use anyhow::{Result, bail};
use aster_protocol::{ExtensionAction as Op, ProjectFeatureConfigReply, Reply};

pub async fn handle(api: &Api, _actor: String, op: Op) -> Result<Reply> {
    match op {
        Op::GetProjectConfig { project } => {
            let (updated, config) = api.db.project_feature_config(project.clone()).await?;
            Ok(Reply::ProjectFeatureConfig(ProjectFeatureConfigReply {
                project,
                updated,
                config,
            }))
        }
        Op::SaveProjectConfig {
            project,
            expected_updated,
            config,
        } => {
            let (updated, config) = api
                .db
                .save_project_feature_config(project.clone(), expected_updated, config)
                .await?;
            Ok(Reply::ProjectFeatureConfig(ProjectFeatureConfigReply {
                project,
                updated,
                config,
            }))
        }
        _ => bail!("unsupported project config operation"),
    }
}
