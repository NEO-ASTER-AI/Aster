use super::*;
use aster_protocol::{ExtensionAction, PackageSource, Role, Skill};

#[tokio::test]
async fn local_skill_import_is_admin_only_and_usable_across_sessions() {
    let server = Server::start().await;
    let host = server.host();
    let _first_session = server.session("text").await;
    let skill = Skill {
        name: "local-brief".into(),
        version: 1,
        description: "Summarize local input".into(),
        instructions: "Brief: {{input}}".into(),
    };
    let import = Call::Extension {
        action: ExtensionAction::ImportLocalSkill {
            digest: aster_context::digest(&serde_json::to_vec(&skill).unwrap()),
            skill,
        },
    };
    assert!(!Role::Reviewer.permits(&import));
    let Reply::Catalog(packages) = host.call(import).await.unwrap() else {
        panic!()
    };
    assert_eq!(
        packages
            .iter()
            .find(|package| package.skill.name == "local-brief")
            .unwrap()
            .source,
        PackageSource::Installed
    );
    let second_session = server.session("slow").await;
    let Reply::Task(task) = host
        .call(Call::Extension {
            action: ExtensionAction::UseSkill {
                name: "local-brief".into(),
                session: second_session,
                input: "the next agent".into(),
                request_id: Uuid::new_v4().to_string(),
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(task.prompt, "Brief: the next agent");
}
