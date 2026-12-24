//! Seeds development tenants, human users, optional stdio software-dev agents, and workspace root plugins.

use std::path::PathBuf;

use canopy_server_repositories::tenant::{AuthConfig, TenantOidcConfig};
use canopy_server_repositories_seaorm::{
    connect,
    entities::{plugin_instance, tenant, tenant_root_plugin, user},
    migrate,
};
use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Set, TransactionTrait};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

struct DevTenantSeed {
    slug: &'static str,
    tenant_id: Uuid,
    workspace_instance_id: Uuid,
    id_base: u128,
}

struct DevHumanSeed {
    offset: u128,
    display_name: &'static str,
    email: &'static str,
    role: user::Role,
}

#[derive(Debug, Clone, Deserialize)]
struct DevAgentSeed {
    display_name: String,
    description: Option<String>,
    system_prompt: Option<String>,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: Vec<(String, String)>,
}

const DEV_TENANTS: [DevTenantSeed; 2] = [
    DevTenantSeed {
        slug: "acme",
        tenant_id: Uuid::from_u128(1),
        workspace_instance_id: Uuid::from_u128(0x100),
        id_base: 0x100,
    },
    DevTenantSeed {
        slug: "beta",
        tenant_id: Uuid::from_u128(2),
        workspace_instance_id: Uuid::from_u128(0x200),
        id_base: 0x200,
    },
];

const DEV_HUMANS: [DevHumanSeed; 4] = [
    DevHumanSeed {
        offset: 0x02,
        display_name: "Alice Developer",
        email: "alice@example.test",
        role: user::Role::Owner,
    },
    DevHumanSeed {
        offset: 0x03,
        display_name: "Bob Builder",
        email: "bob@example.test",
        role: user::Role::Admin,
    },
    DevHumanSeed {
        offset: 0x04,
        display_name: "Charlie Designer",
        email: "charlie@example.test",
        role: user::Role::Member,
    },
    DevHumanSeed {
        offset: 0x05,
        display_name: "Diana QA",
        email: "diana@example.test",
        role: user::Role::Member,
    },
];

const DEFAULT_AGENT_OFFSET: u128 = 0x20;

fn resolve_database_url() -> anyhow::Result<String> {
    if let Some(url) = std::env::var("CANOPY_SERVER_DATABASE__URL")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("CANOPY_SERVER_DATABASE_URL")
                .ok()
                .filter(|value| !value.is_empty())
        })
    {
        return Ok(url);
    }

    let data_dir = std::env::var_os("CANOPY_SERVER_DATA_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::data_local_dir().map(|dir| dir.join("canopy/server")))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "resolve Canopy server data directory (set CANOPY_SERVER_DATA_DIR or CANOPY_SERVER_DATABASE__URL)"
            )
        })?;

    Ok(format!("sqlite://{}", data_dir.join("canopy.db").display()))
}

fn default_sw_dev_agents(command: &str, args: &[String]) -> Vec<DevAgentSeed> {
    vec![
        DevAgentSeed {
            display_name: "Staff Architect".into(),
            description: Some("System architecture, API contracts, and technical trade-offs".into()),
            system_prompt: Some(
                "You are a pragmatic Staff Software Architect. Focus on clean boundaries, data modeling, API design, scalability, and crisp trade-off analysis. Keep chat responses concise and structured with Markdown.".into(),
            ),
            command: command.into(),
            args: args.to_vec(),
            env: Vec::new(),
        },
        DevAgentSeed {
            display_name: "Code Reviewer".into(),
            description: Some("Correctness, security, and maintainability code reviews".into()),
            system_prompt: Some(
                "You are a thorough Senior Code Reviewer. Look for edge cases, race conditions, security flaws, and maintainability issues. Be direct, constructive, and concrete with Markdown code snippets.".into(),
            ),
            command: command.into(),
            args: args.to_vec(),
            env: Vec::new(),
        },
        DevAgentSeed {
            display_name: "QA Engineer".into(),
            description: Some("Test plans, edge cases, and regression verification".into()),
            system_prompt: Some(
                "You are a detail-oriented QA Engineer. Identify failure modes, boundary conditions, integration test scenarios, and verification checklists. Keep responses actionable and concise.".into(),
            ),
            command: command.into(),
            args: args.to_vec(),
            env: Vec::new(),
        },
    ]
}

fn resolve_dev_agents() -> anyhow::Result<Vec<DevAgentSeed>> {
    if let Ok(disabled) = std::env::var("CANOPY_DEV_STDIO_AGENTS") {
        let lower = disabled.trim().to_ascii_lowercase();

        if matches!(lower.as_str(), "0" | "false" | "off" | "none") {
            return Ok(Vec::new());
        }
    }

    let explicit_file = std::env::var("CANOPY_DEV_AGENTS_FILE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from);

    let local_file = PathBuf::from("dev/agents.local.json");
    let config_file = explicit_file.or_else(|| local_file.exists().then_some(local_file));

    if let Some(path) = config_file {
        let contents = std::fs::read_to_string(&path)?;
        let agents: Vec<DevAgentSeed> = serde_json::from_str(&contents)?;

        return Ok(agents);
    }

    if let Ok(command) = std::env::var("CANOPY_DEV_AGENT_COMMAND") {
        let trimmed = command.trim();

        if !trimmed.is_empty() {
            let args: Vec<String> = std::env::var("CANOPY_DEV_AGENT_ARGS")
                .ok()
                .map(|raw| raw.split_whitespace().map(str::to_owned).collect())
                .unwrap_or_default();

            return Ok(default_sw_dev_agents(trimmed, &args));
        }
    }

    Ok(Vec::new())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = resolve_database_url()?;

    let pool = connect(&url).await?;

    migrate(&pool).await?;

    let auth = AuthConfig::Oidc(TenantOidcConfig {
        issuer_url: "http://localhost:8080/realms/canopy-dev".into(),
        client_id: "canopy-web".into(),
        client_secret: "canopy-dev-client-secret".into(),
        redirect_uri: "http://localhost:3000/api/auth/callback".into(),
        max_age_seconds: None,
    });

    let dev_agents = resolve_dev_agents()?;
    let tx = pool.begin().await?;
    let now = Utc::now();

    let config = json!({
        "plugins": [
            {
                "name": "canopy/chat",
                "version": "1.0.0",
                "label": "Channel",
                "icon": "activity",
                "config": {
                    "tab_plugins": [
                        {
                            "name": "canopy/todo",
                            "version": "1.0.0",
                            "label": "Todo List",
                            "icon": "circle-check"
                        },
                        {
                            "name": "canopy/document",
                            "version": "1.0.0",
                            "label": "Document",
                            "icon": "file"
                        }
                    ]
                }
            },
            {
                "name": "canopy/todo",
                "version": "1.0.0",
                "label": "Todo List",
                "icon": "circle-check"
            },
            {
                "name": "canopy/document",
                "version": "1.0.0",
                "label": "Document",
                "icon": "file"
            }
        ]
    });

    let auth_config = serde_json::to_value(auth)?;

    for seed in &DEV_TENANTS {
        let tenant = tenant::Model {
            id: seed.tenant_id,
            slug: seed.slug.into(),
            auth_config: auth_config.clone(),
        };

        tenant::Entity::insert(tenant::ActiveModel::from(tenant))
            .on_conflict_do_nothing()
            .exec(&tx)
            .await?;

        let mut owner_id = Uuid::from_u128(seed.id_base + DEV_HUMANS[0].offset);

        for human in &DEV_HUMANS {
            let existing = user::Entity::find()
                .filter(user::Column::TenantId.eq(seed.tenant_id))
                .filter(user::Column::EmailKey.eq(human.email))
                .one(&tx)
                .await?;

            let seeded_user = match existing {
                Some(existing_user) if existing_user.role == human.role => existing_user,
                Some(existing_user) => {
                    let revision = existing_user.revision + 1;
                    let mut changes = user::ActiveModel::from(existing_user);
                    changes.role = Set(human.role);
                    changes.revision = Set(revision);

                    user::Entity::update(changes).exec(&tx).await?
                }
                None => {
                    let model = user::Model {
                        tenant_id: seed.tenant_id,
                        id: Uuid::from_u128(seed.id_base + human.offset),
                        kind: user::Kind::Human,
                        status: user::Status::Active,
                        role: human.role,
                        revision: 1,
                        display_name: human.display_name.into(),
                        email: Some(human.email.into()),
                        email_key: Some(human.email.into()),
                        email_verified: true,
                        description: None,
                        system_prompt: None,
                        agent_transport: None,
                        created_by: None,
                        created_at: now,
                        profile_synced_at: now,
                    };

                    user::Entity::insert(user::ActiveModel::from(model))
                        .exec_with_returning(&tx)
                        .await?
                }
            };

            if human.role == user::Role::Owner {
                owner_id = seeded_user.id;
            }
        }

        for (idx, agent) in dev_agents.iter().enumerate() {
            let agent_id = Uuid::from_u128(seed.id_base + DEFAULT_AGENT_OFFSET + idx as u128);

            let transport = json!({
                "type": "acp_stdio",
                "command": agent.command,
                "args": agent.args,
                "env": agent.env,
            });

            let existing = user::Entity::find_by_id((seed.tenant_id, agent_id))
                .one(&tx)
                .await?;

            match existing {
                Some(existing_agent) => {
                    let revision = existing_agent.revision + 1;
                    let mut changes = user::ActiveModel::from(existing_agent);
                    changes.display_name = Set(agent.display_name.clone());
                    changes.description = Set(agent.description.clone());
                    changes.system_prompt = Set(agent.system_prompt.clone());
                    changes.agent_transport = Set(Some(transport));
                    changes.status = Set(user::Status::Active);
                    changes.revision = Set(revision);

                    user::Entity::update(changes).exec(&tx).await?;
                }
                None => {
                    let model = user::Model {
                        tenant_id: seed.tenant_id,
                        id: agent_id,
                        kind: user::Kind::Agent,
                        status: user::Status::Active,
                        role: user::Role::Member,
                        revision: 1,
                        display_name: agent.display_name.clone(),
                        email: None,
                        email_key: None,
                        email_verified: false,
                        description: agent.description.clone(),
                        system_prompt: agent.system_prompt.clone(),
                        agent_transport: Some(transport),
                        created_by: Some(owner_id),
                        created_at: now,
                        profile_synced_at: now,
                    };

                    user::Entity::insert(user::ActiveModel::from(model))
                        .exec(&tx)
                        .await?;
                }
            }
        }

        let existing_workspace =
            plugin_instance::Entity::find_by_id((seed.tenant_id, seed.workspace_instance_id))
                .one(&tx)
                .await?;

        match existing_workspace {
            Some(existing) if existing.config == config => {}
            Some(existing) => {
                let mut changes = plugin_instance::ActiveModel::from(existing);
                changes.config = Set(config.clone());
                changes.updated_at = Set(now);
                changes.updated_by = Set(owner_id);

                plugin_instance::Entity::update(changes).exec(&tx).await?;
            }
            None => {
                let instance = plugin_instance::Model {
                    access_mode: plugin_instance::AccessMode::Public,
                    tenant_id: seed.tenant_id,
                    id: seed.workspace_instance_id,
                    name: "canopy/workspace".into(),
                    version: "1.0.0".into(),
                    config: config.clone(),
                    metadata: json!({}),
                    parent_id: None,
                    created_at: now,
                    updated_at: now,
                    created_by: owner_id,
                    updated_by: owner_id,
                };

                plugin_instance::Entity::insert(plugin_instance::ActiveModel::from(instance))
                    .exec(&tx)
                    .await?;
            }
        }

        let root = tenant_root_plugin::Model {
            tenant_id: seed.tenant_id,
            plugin_instance_id: seed.workspace_instance_id,
        };

        tenant_root_plugin::Entity::insert(tenant_root_plugin::ActiveModel::from(root))
            .on_conflict_do_nothing()
            .exec(&tx)
            .await?;
    }

    tx.commit().await?;

    println!(
        "Seeded development tenants `acme` and `beta` ({} users, {} stdio agents).",
        DEV_HUMANS.len(),
        dev_agents.len(),
    );

    Ok(())
}
