use canopy_plugin::{CallError, PluginRpcClient};
use dioxus::prelude::*;

use crate::protocol::{Complete, Create, Identify, List, Todo, TodoError};

async fn change(
    client: PluginRpcClient,
    function: &str,
    args: impl serde::Serialize,
    mut busy: Signal<bool>,
    mut error: Signal<Option<String>>,
    mut refresh: Signal<u64>,
) {
    busy.set(true);
    error.set(None);

    match client
        .call::<_, serde_json::Value, TodoError>(function, args)
        .await
    {
        Ok(_) => refresh += 1,
        Err(CallError::App(TodoError::NotFound)) => {
            refresh += 1;
            error.set(Some(TodoError::NotFound.to_string()));
        }
        Err(message) => error.set(Some(message.to_string())),
    }

    busy.set(false);
}

#[component]
pub fn App() -> Element {
    let client = use_context::<PluginRpcClient>();
    let mut title = use_signal(String::new);
    let mut refresh = use_signal(|| 0u64);
    let mut descending = use_signal(|| false);
    let busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut selected = use_signal(|| None::<Todo>);
    let query_client = client.clone();

    let tasks = use_resource(move || {
        let client = query_client.clone();
        let _ = refresh();
        let descending = descending();

        async move {
            client
                .send_request::<_, Vec<Todo>>(
                    "list",
                    List {
                        limit: 100,
                        descending,
                    },
                )
                .await
                .map_err(|error| error.to_string())
        }
    });

    let result = tasks.read().clone();
    let create_client = client.clone();

    rsx! {
        style { {include_str!("style.css")} }
        main {
            header {
                p { class: "eyebrow", "CANOPY / TODO" }
                h1 { "A little room to get things done." }
                p { class: "intro", "Your tasks are saved in your tenant’s storage. Add one, check it off, and pick up where you left off." }
            }
            form {
                class: "composer",
                onsubmit: move |event| {
                    event.prevent_default();
                    let client = create_client.clone();
                    let value = title().trim().to_owned();

                    async move {
                        if value.is_empty() || busy() { return; }

                        change(client, "create", Create { id: uuid::Uuid::new_v4().to_string(), title: value }, busy, error, refresh).await;

                        if error().is_none() { title.set(String::new()); }
                    }
                },
                label { r#for: "new-task", class: "sr-only", "New task" }
                input {
                    id: "new-task", placeholder: "What needs doing?", maxlength: 200,
                    value: "{title}", disabled: busy(), autocomplete: "off",
                    oninput: move |event| title.set(event.value()),
                }
                button { r#type: "submit", disabled: busy() || title().trim().is_empty(), "Add task" }
            }
            section { class: "tasks", aria_label: "Tasks",
                div { class: "toolbar",
                    h2 { "Your list" }
                    div { class: "controls",
                        label { r#for: "sort", "Order" }
                        select { id: "sort", value: if descending() { "desc" } else { "asc" },
                            onchange: move |event| descending.set(event.value() == "desc"),
                            option { value: "asc", "ID ascending" }
                            option { value: "desc", "ID descending" }
                        }
                        button { class: "secondary", disabled: busy(), onclick: move |_| refresh += 1, "Refresh" }
                    }
                }
                if let Some(message) = error() { p { class: "error", role: "alert", "{message}" } }
                match result {
                    None => rsx! { p { class: "empty", role: "status", "Loading your tasks…" } },
                    Some(Err(message)) => rsx! { p { class: "error", role: "alert", "Couldn’t load tasks: {message}" } },
                    Some(Ok(items)) if items.is_empty() => rsx! { div { class: "empty",
                        h3 { "A clear slate." }
                        p { "Add your first task above. It will still be here after a refresh." }
                    } },
                    Some(Ok(items)) => rsx! {
                        p { class: "count", "{items.len()} tasks · showing up to 100" }
                        ul {
                            for task in items {
                                {
                                    let toggle_client = client.clone();
                                    let delete_client = client.clone();
                                    let read_client = client.clone();
                                    let toggle_id = task.id.clone();
                                    let delete_id = task.id.clone();
                                    let read_id = task.id.clone();
                                    let completed = task.completed;

                                    rsx! { li { key: "{task.id}",
                                        input { r#type: "checkbox", aria_label: "Complete {task.title}", checked: completed, disabled: busy(),
                                            onchange: move |_| {
                                                let client = toggle_client.clone();
                                                let id = toggle_id.clone();

                                                async move { change(client, "complete", Complete { id, completed: !completed }, busy, error, refresh).await }
                                            },
                                        }
                                        div { class: "task-text",
                                            span { class: if completed { "done" } else { "" }, "{task.title}" }
                                            small { "Revision {task.revision}" }
                                        }
                                        button { class: "secondary", disabled: busy(),
                                            onclick: move |_| {
                                                let client = read_client.clone();
                                                let id = read_id.clone();

                                                async move {
                                                    match client.send_request::<_, Option<Todo>>("get", Identify { id }).await {
                                                        Ok(task) => selected.set(task),
                                                        Err(message) => error.set(Some(message.to_string())),
                                                    }
                                                }
                                            }, "Details"
                                        }
                                        button { class: "delete", disabled: busy(), aria_label: "Delete {task.title}",
                                            onclick: move |_| {
                                                let client = delete_client.clone();
                                                let id = delete_id.clone();
                                                selected.set(None);

                                                async move { change(client, "delete", Identify { id }, busy, error, refresh).await }
                                            }, "Delete"
                                        }
                                    } }
                                }
                            }
                        }
                    },
                }
            }
            if let Some(task) = selected() {
                aside { class: "details",
                    h2 { "Last loaded task" }
                    p { "{task.title}" }
                    dl {
                        dt { "ID" } dd { "{task.id}" }
                        dt { "Revision" } dd { "{task.revision}" }
                        dt { "Created" } dd { "{task.created_at}" }
                        dt { "Updated" } dd { {task.updated_at.unwrap_or_else(|| "—".into())} }
                    }
                }
            }
        }
    }
}
