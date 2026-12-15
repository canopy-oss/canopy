use canopy_plugin::{ChildCursor, PluginInstanceId, prelude::*};
use dioxus::prelude::*;

use crate::protocol::{
    AllowedWorkspacePlugin, WorkspaceApiClient, WorkspaceEntry, WorkspaceEvent, WorkspacePage,
};

const PAGE_SIZE: std::num::NonZeroU16 = std::num::NonZeroU16::new(50).unwrap();

fn plugin_option_value(plugin: &AllowedWorkspacePlugin) -> String {
    format!("{}@{}", plugin.name, plugin.version)
}

fn plugin_display_name(plugin: &AllowedWorkspacePlugin) -> &str {
    plugin.label.as_deref().unwrap_or(&plugin.name)
}

#[component]
pub fn App() -> Element {
    let client = use_client::<WorkspaceApiClient>();
    let mut creating = use_signal(|| false);
    let mut new_name = use_signal(String::new);
    let mut selected_plugin_key = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut allowed_plugins = use_signal(Vec::<AllowedWorkspacePlugin>::new);
    let mut workspace = use_signal(|| None::<Result<WorkspacePage, String>>);
    let mut selected = use_signal(|| None::<PluginInstanceId>);
    let mut history = use_signal(Vec::<ChildCursor>::new);
    let mut loading = use_signal(|| false);
    let mut revision = use_signal(|| 0_u64);
    let mut generation = use_signal(|| 0_u64);
    let link = use_host_link_state();
    let plugins_client = client.clone();
    let load_client = client.clone();

    use_events::<WorkspaceEvent>(move |_| {
        revision += 1;
    });

    use_effect(move || {
        if link() != HostLinkState::Connected {
            return;
        }

        let client = plugins_client.clone();

        spawn(async move {
            if let Ok(plugins) = client.allowed_workspace_plugins().await {
                allowed_plugins.set(plugins);
            }
        });
    });

    use_effect(move || {
        revision.read();

        let after = history.read().last().copied();
        let requested = *generation.peek() + 1;
        generation.set(requested);

        if link() != HostLinkState::Connected {
            return;
        }

        loading.set(true);

        let client = load_client.clone();

        spawn(async move {
            let result = client
                .list_workspaces(PAGE_SIZE, after)
                .await
                .map_err(|error| error.to_string());

            if requested != *generation.peek() {
                return;
            }

            if after.is_some() && result.as_ref().is_ok_and(|page| page.entries.is_empty()) {
                history.write().pop();

                return;
            }

            workspace.set(Some(result));
            loading.set(false);
        });
    });

    let state = workspace.read().clone();
    let available_plugins = allowed_plugins.read().clone();

    let (entries, next) = match &state {
        Some(Ok(page)) => (&page.entries[..], page.next),
        _ => (&[][..], None),
    };

    let selected_id = selected();

    let active_entry = entries
        .iter()
        .find(|entry| Some(entry.plugin.instance_id) == selected_id)
        .or_else(|| entries.first())
        .cloned();

    if selected_plugin_key().is_empty()
        && let Some(first) = available_plugins.first()
    {
        selected_plugin_key.set(plugin_option_value(first));
    }

    let active_id = active_entry.as_ref().map(|entry| entry.plugin.instance_id);

    let create_client = client.clone();
    let create_available = available_plugins.clone();

    rsx! {
        style { {include_str!("style.css")} }
        div { class: "shell",
            aside { class: "sidebar", aria_label: "Workspace items",
                div { class: "sidebar-header",
                    div {
                        p { class: "eyebrow", "CANOPY / WORKSPACE" }
                        h1 { "Spaces" }
                    }
                    button {
                        class: "new-button",
                        disabled: busy() || available_plugins.is_empty(),
                        onclick: move |_| {
                            error.set(None);
                            creating.set(!creating());
                        },
                        if creating() { "Close" } else { "+ New" }
                    }
                }

                if creating() {
                    form {
                        class: "new-form",
                        onsubmit: move |event| {
                            event.prevent_default();

                            let client = create_client.clone();
                            let name = new_name().trim().to_owned();
                            let plugin_key = selected_plugin_key();

                            let chosen = create_available
                                .iter()
                                .find(|plugin| plugin_option_value(plugin) == plugin_key)
                                .cloned();

                            async move {
                                if name.is_empty() || busy() {
                                    return;
                                }

                                let Some(plugin) = chosen else {
                                    error.set(Some("Select a plugin type.".into()));
                                    return;
                                };

                                busy.set(true);
                                error.set(None);

                                match client
                                    .create(name, plugin.name, plugin.version)
                                    .await
                                {
                                    Ok(entry) => {
                                        new_name.set(String::new());
                                        creating.set(false);

                                        selected.set(Some(entry.plugin.instance_id));
                                        revision += 1;
                                    }
                                    Err(err) => error.set(Some(err.to_string())),
                                }

                                busy.set(false);
                            }
                        },
                        label { r#for: "plugin-type", "Plugin" }
                        select {
                            id: "plugin-type",
                            value: "{selected_plugin_key}",
                            disabled: busy(),
                            onchange: move |event| selected_plugin_key.set(event.value()),
                            for plugin in available_plugins.iter() {
                                option {
                                    key: "{plugin.name}@{plugin.version}",
                                    value: "{plugin_option_value(plugin)}",
                                    "{plugin_display_name(plugin)} ({plugin.version})"
                                }
                            }
                        }
                        label { r#for: "entry-name", "Name" }
                        input {
                            id: "entry-name",
                            placeholder: "e.g. Groceries, Sprint Tasks",
                            maxlength: 100,
                            value: "{new_name}",
                            disabled: busy(),
                            autocomplete: "off",
                            oninput: move |event| new_name.set(event.value()),
                        }
                        div { class: "form-actions",
                            button {
                                r#type: "submit",
                                disabled: busy() || new_name().trim().is_empty(),
                                "Create"
                            }
                            button {
                                r#type: "button",
                                class: "secondary",
                                disabled: busy(),
                                onclick: move |_| creating.set(false),
                                "Cancel"
                            }
                        }
                    }
                }

                if let Some(message) = error() {
                    p { class: "error", role: "alert", "{message}" }
                }

                div { class: "entry-list",
                    match &state {
                        None => rsx! { p { class: "sidebar-status", role: "status", "Loading workspace…" } },
                        Some(Err(message)) => rsx! { p { class: "error", role: "alert", "Failed to load workspace: {message}" } },
                        Some(Ok(_)) if entries.is_empty() => rsx! {
                            div { class: "sidebar-empty",
                                p { "No items yet." }
                                p { class: "hint", "Click + New to add your first plugin." }
                            }
                        },
                        Some(Ok(_)) => rsx! {
                            ul {
                                for entry in entries.iter() {
                                    {
                                        let is_active = active_id == Some(entry.plugin.instance_id);
                                        let select_id = entry.plugin.instance_id;
                                        let delete_id = entry.plugin.instance_id.to_string();
                                        let delete_client = client.clone();

                                        rsx! {
                                            li {
                                                key: "{entry.plugin.instance_id}",
                                                class: if is_active { "entry active" } else { "entry" },
                                                button {
                                                    r#type: "button",
                                                    class: "entry-select",
                                                    onclick: move |_| {
                                                        selected.set(Some(select_id));
                                                    },
                                                    span { class: "entry-name", "{entry.name}" }
                                                    span { class: "entry-meta", "{entry.plugin.name}" }
                                                }
                                                button {
                                                    r#type: "button",
                                                    class: "entry-delete",
                                                    aria_label: "Delete {entry.name}",
                                                    disabled: busy(),
                                                    onclick: move |_| {
                                                        let client = delete_client.clone();
                                                        let id = delete_id.clone();

                                                        async move {
                                                            if busy() {
                                                                return;
                                                            }

                                                            busy.set(true);
                                                            error.set(None);

                                                            if let Err(err) = client.delete(id).await {
                                                                error.set(Some(err.to_string()));
                                                            }

                                                            busy.set(false);
                                                        }
                                                    },
                                                    "×"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        },
                    }
                }

                if !history.read().is_empty() || next.is_some() {
                    div { class: "form-actions",
                        button {
                            class: "secondary",
                            disabled: loading() || busy() || history.read().is_empty(),
                            onclick: move |_| {
                                history.write().pop();
                                selected.set(None);
                            },
                            "Previous"
                        }
                        button {
                            disabled: loading() || busy() || next.is_none(),
                            onclick: move |_| {
                                if let Some(cursor) = next {
                                    history.write().push(cursor);
                                    selected.set(None);
                                }
                            },
                            "Next"
                        }
                    }
                }
            }

            main { class: "content",
                if let Some(WorkspaceEntry { name, plugin, .. }) = active_entry {
                    PluginInstance {
                        instance_id: plugin.instance_id.to_string(),
                        name: plugin.name.to_string(),
                        version: plugin.version.to_string(),
                        class: Some("plugin-frame".into()),
                        title: Some(name),
                    }
                } else {
                    div { class: "content-empty",
                        h2 { "Pick a space or start a new one." }
                        p { "Each item in the sidebar runs as its own isolated plugin instance." }
                    }
                }
            }
        }
    }
}
