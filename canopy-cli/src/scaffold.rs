use std::{
    fs,
    path::{Path, PathBuf},
};

use canopy_protocol::{PluginName, PluginVersion};
use serde_json::json;

/// Input parameters for [`PluginScaffoldService::create`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaffoldRequest {
    pub name: PluginName,
    pub version: PluginVersion,
    pub dir: Option<PathBuf>,
    pub plugin_sdk: Option<PathBuf>,
}

/// Result returned after scaffolding a new plugin project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaffoldOutput {
    pub dir: PathBuf,
    pub name: PluginName,
    pub version: PluginVersion,
}

/// Errors returned by [`PluginScaffoldService`].
#[derive(Debug, thiserror::Error)]
pub enum PluginScaffoldError {
    #[error("target directory already exists and is not empty: {}", .0.display())]
    DirectoryNotEmpty(PathBuf),
    #[error("scaffold I/O error: {0}")]
    Io(#[source] anyhow::Error),
}

/// Generates a new TypeScript/NSH Canopy plugin project directory.
#[derive(Default)]
pub struct PluginScaffoldService;

impl PluginScaffoldService {
    pub fn new() -> Self {
        Self
    }

    pub fn create(&self, request: &ScaffoldRequest) -> Result<ScaffoldOutput, PluginScaffoldError> {
        let cwd = std::env::current_dir().map_err(|err| PluginScaffoldError::Io(err.into()))?;
        let slug = plugin_slug(request.name.as_str());

        let target_dir = match &request.dir {
            Some(path) if path.is_absolute() => path.clone(),
            Some(path) => cwd.join(path),
            None => cwd.join(&slug),
        };

        ensure_empty_or_absent(&target_dir)?;

        let src_dir = target_dir.join("src");

        fs::create_dir_all(&src_dir).map_err(|err| PluginScaffoldError::Io(err.into()))?;

        let sdk_dir = request.plugin_sdk.as_ref().map(|path| {
            let abs = if path.is_absolute() {
                path.clone()
            } else {
                cwd.join(path)
            };

            fs::canonicalize(&abs).unwrap_or(abs)
        });

        let sdk_dep = match &sdk_dir {
            Some(path) => format!("file:{}", path.display()),
            None => format!("^{}", env!("CARGO_PKG_VERSION")),
        };

        let dev_script = match &sdk_dir {
            Some(path) => format!("canopy plugin dev --plugin-sdk \"{}\"", path.display()),
            None => "canopy plugin dev".to_owned(),
        };

        let title = title_case(&slug);

        let package_json = serde_json::to_string_pretty(&json!({
            "name": request.name.as_str(),
            "version": request.version.as_str(),
            "description": format!("{title} plugin for Canopy"),
            "private": true,
            "type": "module",
            "files": ["dist"],
            "scripts": {
                "dev": dev_script,
                "build": "canopy plugin build",
                "prepack": "canopy plugin build",
                "typecheck": "tsc --noEmit"
            },
            "canopy": {
                "displayName": title,
                "frontend": "src/frontend.tsx",
                "server": "src/service.ts"
            },
            "dependencies": {
                "@canopy-oss/plugin-sdk": sdk_dep
            }
        }))
        .map_err(|err| PluginScaffoldError::Io(err.into()))?;

        write_project_file(
            &target_dir.join("package.json"),
            &format!("{package_json}\n"),
        )?;

        let tsconfig_value = match &sdk_dir {
            Some(path) => json!({
                "extends": path.join("tsconfig.base.json").display().to_string(),
                "compilerOptions": {
                    "paths": {
                        "nsh": [path.join("types/nsh/index.d.ts").display().to_string()],
                        "nsh/*": [path.join("types/nsh/*.d.ts").display().to_string()],
                        "nsh-longbridge": [path.join("types/nsh-longbridge.d.ts").display().to_string()],
                        "@canopy-oss/plugin-sdk/client": [path.join("ts/client.ts").display().to_string()],
                        "@canopy-oss/plugin-sdk/live": [path.join("ts/live.ts").display().to_string()],
                        "@canopy-oss/plugin-sdk/server": [path.join("ts/server.ts").display().to_string()]
                    }
                },
                "include": ["src/**/*.ts", "src/**/*.tsx"]
            }),
            None => json!({
                "extends": "@canopy-oss/plugin-sdk/tsconfig.json",
                "include": ["src/**/*.ts", "src/**/*.tsx"]
            }),
        };

        let tsconfig = serde_json::to_string_pretty(&tsconfig_value)
            .map_err(|err| PluginScaffoldError::Io(err.into()))?;

        write_project_file(&target_dir.join("tsconfig.json"), &format!("{tsconfig}\n"))?;

        if let Some(sdk_path) = &sdk_dir {
            let nsh_json = serde_json::to_string_pretty(&json!({
                "resolve": {
                    "alias": {
                        "@canopy-oss/plugin-sdk/client": sdk_path.join("ts/client.ts").display().to_string(),
                        "@canopy-oss/plugin-sdk/live": sdk_path.join("ts/live.ts").display().to_string(),
                        "@canopy-oss/plugin-sdk/server": sdk_path.join("ts/server.ts").display().to_string()
                    }
                }
            }))
            .map_err(|err| PluginScaffoldError::Io(err.into()))?;

            write_project_file(&target_dir.join("nsh.json"), &format!("{nsh_json}\n"))?;
        }

        write_project_file(&src_dir.join("service.ts"), &starter_service(&title))?;
        write_project_file(&src_dir.join("frontend.tsx"), &starter_frontend(&title))?;

        Ok(ScaffoldOutput {
            dir: target_dir,
            name: request.name.clone(),
            version: request.version.clone(),
        })
    }
}

fn ensure_empty_or_absent(dir: &Path) -> Result<(), PluginScaffoldError> {
    if !dir.exists() {
        return Ok(());
    }

    let mut entries = fs::read_dir(dir).map_err(|err| PluginScaffoldError::Io(err.into()))?;

    if entries.next().is_some() {
        return Err(PluginScaffoldError::DirectoryNotEmpty(dir.to_path_buf()));
    }

    Ok(())
}

fn write_project_file(path: &Path, contents: &str) -> Result<(), PluginScaffoldError> {
    fs::write(path, contents).map_err(|err| PluginScaffoldError::Io(err.into()))
}

fn plugin_slug(name: &str) -> String {
    name.rsplit('/').next().unwrap_or(name).to_owned()
}

fn title_case(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();

            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn starter_service(title: &str) -> String {
    format!(
        r#"import {{
  CanopyError,
  CanopyPlugin,
  event,
  param,
  rpc,
  service,
  type StoredObject,
}} from "@canopy-oss/plugin-sdk/server";

export interface Entry {{
  id: string;
  text: string;
  createdBy: string;
  createdAt: string;
}}

export class PluginEvents {{
  @event("Emitted when a new entry is created")
  "entry.created"!: Entry;

  @event("Emitted when an entry is deleted")
  "entry.deleted"!: {{ id: string }};
}}

const COLLECTION = "entries";

@service("{title} plugin", {{ events: PluginEvents }})
export default class PluginService extends CanopyPlugin<{{ events: PluginEvents }}> {{
  @rpc("List entries")
  async list(): Promise<Entry[]> {{
    const page = await this.runtime.queryObjects<Entry>({{
      collectionKey: COLLECTION,
      limit: 100,
      direction: "desc",
    }});

    return page.objects.map((obj: StoredObject<Entry>) => obj.value);
  }}

  @rpc("Create an entry")
  async create(@param("Entry text") text: string): Promise<Entry> {{
    const trimmed = text.trim();

    if (!trimmed) {{
      throw CanopyError.invalidArgument("Text must not be empty");
    }}

    const id = `${{Date.now()}}-${{crypto.randomUUID().slice(0, 8)}}`;
    const entry: Entry = {{
      id,
      text: trimmed,
      createdBy: this.userId,
      createdAt: new Date().toISOString(),
    }};

    await this.runtime.putObject<Entry>({{
      key: {{ collectionKey: COLLECTION, rangeKey: id }},
      value: entry,
    }});

    this.emitEvent("entry.created", entry);

    return entry;
  }}

  @rpc("Remove an entry by ID")
  async remove(@param("Entry ID") id: string): Promise<boolean> {{
    const deleted = await this.runtime.deleteObject({{
      collectionKey: COLLECTION,
      rangeKey: id,
    }});

    if (deleted) {{
      this.emitEvent("entry.deleted", {{ id }});
    }}

    return deleted !== null;
  }}
}}
"#
    )
}

fn starter_frontend(title: &str) -> String {
    format!(
        r#"import {{ mount, resource, signal, Text, View }} from "nsh";
import {{
  Alert,
  AlertDescription,
  Badge,
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
  Input,
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemTitle,
  Spinner,
}} from "nsh-longbridge";
import {{ CanopyProvider, useCanopy }} from "@canopy-oss/plugin-sdk/client";
import type PluginService from "./service";
import type {{ Entry }} from "./service";

function App() {{
  const {{ rpc, linkState, currentUser, onEvent }} = useCanopy<PluginService>();
  const draft = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);

  const entries = resource(
    () => (linkState() === "connected" ? true : null),
    async (): Promise<Entry[]> => (await rpc.list()) ?? [],
    {{ initialValue: [] as Entry[] }},
  );

  onEvent({{
    "entry.created": (entry) => {{
      const current = entries() ?? [];

      if (!current.some((item) => item.id === entry.id)) {{
        entries.mutate([entry, ...current]);
      }}
    }},
    "entry.deleted": ({{ id }}) => {{
      entries.mutate((entries() ?? []).filter((item) => item.id !== id));
    }},
  }});

  const submit = async () => {{
    const text = draft().trim();

    if (!text || busy() || linkState() !== "connected") {{
      return;
    }}

    busy.set(true);
    error.set(null);

    try {{
      await rpc.create(text);
      draft.set("");
    }} catch (err: unknown) {{
      error.set(err instanceof Error ? err.message : String(err));
    }} finally {{
      busy.set(false);
    }}
  }};

  const remove = async (id: string) => {{
    if (busy() || linkState() !== "connected") {{
      return;
    }}

    busy.set(true);
    error.set(null);

    try {{
      await rpc.remove(id);
    }} catch (err: unknown) {{
      error.set(err instanceof Error ? err.message : String(err));
    }} finally {{
      busy.set(false);
    }}
  }};

  const items = () => entries() ?? [];

  return (
    <View class="flex-1 bg-background p-6 gap-4">
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-row items-center gap-2">
          <Text class="text-xl font-semibold text-foreground">{title}</Text>
          <Badge variant="secondary">{{String(items().length)}}</Badge>
        </View>
        <Badge variant={{linkState() === "connected" ? "outline" : "destructive"}}>
          {{linkState() === "connected"
            ? currentUser()?.displayName ?? "Connected"
            : "Disconnected"}}
        </Badge>
      </View>

      <View class="flex-row items-center gap-2">
        <View class="flex-1">
          <Input
            value={{draft()}}
            disabled={{busy() || linkState() !== "connected"}}
            placeholder="Add an entry..."
            onChange={{({{ value }}) => draft.set(value)}}
            onSubmit={{() => void submit()}}
          />
        </View>
        <Button
          icon="plus"
          loading={{busy()}}
          disabled={{!draft().trim() || busy() || linkState() !== "connected"}}
          onPress={{() => void submit()}}
        >
          Add
        </Button>
      </View>

      {{error() !== null && (
        <Alert variant="destructive" icon="octagon-x">
          <AlertDescription>{{error()}}</AlertDescription>
        </Alert>
      )}}

      {{entries.loading() && items().length === 0 ? (
        <View class="flex-1 items-center justify-center">
          <Spinner />
        </View>
      ) : items().length === 0 ? (
        <Empty class="flex-1">
          <EmptyHeader>
            <EmptyTitle>No entries yet</EmptyTitle>
            <EmptyDescription>Add your first item above to test live RPCs and events.</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <Card>
          <CardHeader>
            <CardTitle>Entries</CardTitle>
          </CardHeader>
          <CardContent class="gap-1">
            {{items().map((item) => (
              <Item size="sm">
                <ItemContent>
                  <ItemTitle>{{item.text}}</ItemTitle>
                  <ItemDescription>{{item.createdAt}}</ItemDescription>
                </ItemContent>
                <ItemActions>
                  <Button
                    variant="ghost"
                    size="xs"
                    icon="trash-2"
                    iconOnly
                    disabled={{busy() || linkState() !== "connected"}}
                    onPress={{() => void remove(item.id)}}
                    accessibilityLabel={{`Delete ${{item.text}}`}}
                  />
                </ItemActions>
              </Item>
            ))}}
          </CardContent>
        </Card>
      )}}
    </View>
  );
}}

mount(() => (
  <CanopyProvider>
    <App />
  </CanopyProvider>
));
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_valid_plugin_project_and_rejects_non_empty_target() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("notes");

        let request = ScaffoldRequest {
            name: "@acme/notes".parse().unwrap(),
            version: "0.1.0".parse().unwrap(),
            dir: Some(target.clone()),
            plugin_sdk: Some(temp.path().join("sdk")),
        };

        let output = PluginScaffoldService::new().create(&request).unwrap();

        assert_eq!(output.dir, target);
        assert!(!target.join("canopy-plugin.toml").exists());
        assert!(target.join("package.json").is_file());
        assert!(target.join("tsconfig.json").is_file());
        assert!(target.join("nsh.json").is_file());
        assert!(target.join("src/service.ts").is_file());
        assert!(target.join("src/frontend.tsx").is_file());

        let manifest = fs::read_to_string(target.join("package.json")).unwrap();
        assert!(manifest.contains("\"@acme/notes\""));
        assert!(manifest.contains("\"displayName\": \"Notes\""));
        assert!(manifest.contains("\"@canopy-oss/plugin-sdk\""));

        let err = PluginScaffoldService::new().create(&request).unwrap_err();
        assert!(matches!(err, PluginScaffoldError::DirectoryNotEmpty(_)));
    }

    #[test]
    fn defaults_sdk_dependency_to_workspace_version_range() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("published-sdk");

        let request = ScaffoldRequest {
            name: "@acme/notes".parse().unwrap(),
            version: "0.1.0".parse().unwrap(),
            dir: Some(target.clone()),
            plugin_sdk: None,
        };

        PluginScaffoldService::new().create(&request).unwrap();

        let manifest = fs::read_to_string(target.join("package.json")).unwrap();

        let expected = format!(
            "\"@canopy-oss/plugin-sdk\": \"^{}\"",
            env!("CARGO_PKG_VERSION")
        );

        assert!(manifest.contains(&expected), "{manifest}");

        let tsconfig = fs::read_to_string(target.join("tsconfig.json")).unwrap();

        assert!(
            tsconfig.contains("\"@canopy-oss/plugin-sdk/tsconfig.json\""),
            "{tsconfig}"
        );
    }
}
