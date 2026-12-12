use std::collections::BTreeMap;

use canopy_plugin::prelude::*;
use dioxus::prelude::*;

use crate::protocol::{
    AvailablePlugin, WorkspaceApiClient, WorkspaceEntry, WorkspaceEvent, WorkspaceState,
};

#[derive(Clone, Default)]
struct WorkspaceView {
    available_plugins: Vec<AvailablePlugin>,
    entries: BTreeMap<String, WorkspaceEntry>,
    selected_id: Option<String>,
}

impl From<WorkspaceState> for WorkspaceView {
    fn from(state: WorkspaceState) -> Self {
        let entries = state
            .entries
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();

        Self {
            available_plugins: state.available_plugins,
            entries,
            selected_id: None,
        }
    }
}

impl WorkspaceView {
    fn select(&mut self, id: String) {
        self.selected_id = Some(id);
    }

    fn apply_event(&mut self, event: WorkspaceEvent) {
        match event {
            WorkspaceEvent::EntryCreated(entry) => {
                self.entries.insert(entry.id.clone(), entry);
            }
            WorkspaceEvent::EntryDeleted(entry) => {
                self.entries.remove(&entry.id);

                if self.selected_id.as_deref() == Some(entry.id.as_str()) {
                    self.selected_id = None;
                }
            }
        }
    }

    fn ordered_entries(&self) -> Vec<WorkspaceEntry> {
        let mut entries: Vec<WorkspaceEntry> = self.entries.values().cloned().collect();

        entries.sort_by(|left, right| left.created_at.cmp(&right.created_at));
        entries
    }

    fn active_entry(&self, ordered: &[WorkspaceEntry]) -> Option<WorkspaceEntry> {
        self.selected_id
            .as_deref()
            .and_then(|id| self.entries.get(id).cloned())
            .or_else(|| ordered.first().cloned())
    }
}

fn plugin_option_value(plugin: &AvailablePlugin) -> String {
    format!("{}@{}", plugin.name, plugin.version)
}

fn plugin_display_name(plugin: &AvailablePlugin) -> &str {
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
    let mut workspace = use_signal(|| None::<Result<WorkspaceView, String>>);

    let load_client = client.clone();

    use_on_host_link_change(move |state| {
        if state != HostLinkState::Connected {
            return;
        }

        let client = load_client.clone();

        spawn(async move {
            let result = client
                .list()
                .await
                .map(WorkspaceView::from)
                .map_err(|error| error.to_string());

            workspace.set(Some(result));
        });
    });

    use_events::<WorkspaceEvent>(move |event| {
        if let Some(Ok(view)) = workspace.write().as_mut() {
            view.apply_event(event);
        }
    });

    let state = workspace.read().clone();

    let (available_plugins, entries, active_entry) = match &state {
        Some(Ok(view)) => {
            let ordered = view.ordered_entries();
            let active = view.active_entry(&ordered);

            (view.available_plugins.clone(), ordered, active)
        }
        _ => (Vec::new(), Vec::new(), None),
    };

    if selected_plugin_key().is_empty()
        && let Some(first) = available_plugins.first()
    {
        selected_plugin_key.set(plugin_option_value(first));
    }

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
                                        new_name.set(String::new());
                                        creating.set(false);

                                        if let Some(Ok(view)) = workspace.write().as_mut() {
                                            view.select(entry.id);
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
                                                    onclick: move |_| {
                                                        if let Some(Ok(view)) = workspace.write().as_mut() {
                                                            view.select(select_id.clone());
                                                        }
                                                    },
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
