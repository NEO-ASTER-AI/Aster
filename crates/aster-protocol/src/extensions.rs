use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    pub name: String,
    pub version: u32,
    pub description: String,
    pub instructions: String,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PackageSource {
    BuiltIn,
    #[default]
    Server,
    Installed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Package {
    pub skill: Skill,
    pub installed: Option<u32>,
    pub digest: String,
    #[serde(default)]
    pub source: PackageSource,
    #[serde(default)]
    pub category: String,
    #[serde(default = "default_catalog_match")]
    pub installed_matches_catalog: bool,
}
fn default_catalog_match() -> bool {
    true
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub session: String,
    pub prompt: String,
    pub seconds: u32,
    pub enabled: bool,
    pub next: Option<i64>,
    pub last_task: Option<String>,
    pub last_state: Option<String>,
    pub webhook: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpService {
    pub name: String,
    pub transport: String,
    pub origin: String,
    pub protocol: String,
    pub authenticated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Tool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub schema: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExtensionAction {
    Catalog,
    ImportLocalSkill {
        skill: Skill,
        digest: String,
    },
    Install {
        name: String,
        digest: String,
    },
    Uninstall {
        name: String,
    },
    UpdateRoutine {
        id: String,
        name: String,
        session: String,
        prompt: String,
        seconds: u32,
    },
    UseSkill {
        name: String,
        session: String,
        input: String,
        request_id: String,
    },
    Routines,
    Create {
        name: String,
        session: String,
        prompt: String,
        seconds: u32,
    },
    Enable {
        id: String,
        enabled: bool,
    },
    Remove {
        id: String,
    },
    Trigger {
        id: String,
        request_id: String,
    },
    Webhook {
        id: String,
        enabled: bool,
    },
    Servers,
    Services,
    Tools {
        server: String,
    },
    Invoke {
        server: String,
        tool: String,
        arguments: serde_json::Value,
        session: String,
    },
    Result {
        approval: String,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookRequest {
    pub request_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_from_older_servers_keep_deserializing() {
        let package: Package = serde_json::from_str(
            r#"{"skill":{"name":"legacy","version":2,"description":"desc","instructions":"do"},"installed":null,"digest":"abc"}"#,
        )
        .unwrap();
        assert_eq!(package.source, PackageSource::Server);
        assert!(package.category.is_empty());
        assert!(package.installed_matches_catalog);
    }
}
