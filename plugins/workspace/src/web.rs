use canopy_plugin::prelude::*;
use dioxus::prelude::*;

use crate::protocol::{AvailablePlugin, WorkspaceApiClient, WorkspaceEntry};

fn plugin_option_value(plugin: &AvailablePlugin) -> String {
    format!("{}@{}", plugin.name, plugin.version)
}

fn plugin_display_name(plugin: &AvailablePlugin) -> &str {
    plugin.label.as_deref().unwrap_or(&plugin.name)
}

#[component]
pub fn App() -> Element {
    let client = use_client::<WorkspaceApiClient>();
    let mut selected_id = use_signal(|| None::<String>);
    let mut creating = use_signal(|| false);
    let mut new_name = use_signal(String::new);
    let mut selected_plugin_key = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);

    let load_client = client.clone();

    let mut workspace = use_resource(move || {
        let client = load_client.clone();

        async move { client.list().await.map_err(|error| error.to_string()) }
    });

    let state = workspace.read().clone();

    let (available_plugins, entries) = match &state {
        Some(Ok(state)) => (state.available_plugins.clone(), state.entries.clone()),
        _ => (Vec::new(), Vec::new()),
    };

    if selected_plugin_key().is_empty()
        && let Some(first) = available_plugins.first()
    {
        selected_plugin_key.set(plugin_option_value(first));
    }

    let active_entry = selected_id()
        .and_then(|id| entries.iter().find(|entry| entry.id == id).cloned())
        .or_else(|| entries.first().cloned());

    let active_id = active_entry.as_ref().map(|entry| entry.id.clone());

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
                                        let id = entry.id.clone();

                                        new_name.set(String::new());
                                        creating.set(false);
                                        selected_id.set(Some(id));

                                        if let Some(Ok(current)) = workspace.write().as_mut() {
                                            current.entries.push(entry);
                                        }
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
                                        let is_active = active_id.as_deref() == Some(entry.id.as_str());
                                        let select_id = entry.id.clone();
                                        let delete_id = entry.id.clone();
                                        let delete_client = client.clone();

                                        rsx! {
                                            li {
                                                key: "{entry.id}",
                                                class: if is_active { "entry active" } else { "entry" },
                                                button {
                                                    r#type: "button",
                                                    class: "entry-select",
                                                    onclick: move |_| selected_id.set(Some(select_id.clone())),
                                                    span { class: "entry-name", "{entry.name}" }
                                                    span { class: "entry-meta", "{entry.plugin_name}" }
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

                                                            match client.delete(id.clone()).await {
                                                                Ok(_) => {
                                                                    if let Some(Ok(current)) = workspace.write().as_mut() {
                                                                        current.entries.retain(|item| item.id != id);
                                                                    }

                                                                    if selected_id().as_deref() == Some(id.as_str()) {
                                                                        selected_id.set(None);
                                                                    }
                                                                }
                                                                Err(err) => error.set(Some(err.to_string())),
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
            }

            main { class: "content",
                if let Some(WorkspaceEntry { id, name, plugin_name, plugin_version, .. }) = active_entry {
                    PluginInstance {
                        instance_id: id,
                        name: plugin_name,
                        version: plugin_version,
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
