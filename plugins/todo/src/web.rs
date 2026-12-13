use std::collections::BTreeMap;

use canopy_plugin::prelude::*;
use dioxus::prelude::*;

use crate::protocol::{Todo, TodoApiClient, TodoError, TodoEvent, TodoPage};

const PAGE_SIZE: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

#[derive(Clone, Default)]
struct TodoList {
    items: BTreeMap<String, Todo>,
    selected_id: Option<String>,
    next: Option<String>,
}

impl From<TodoPage> for TodoList {
    fn from(page: TodoPage) -> Self {
        let items = page
            .items
            .into_iter()
            .map(|todo| (todo.id.clone(), todo))
            .collect();

        Self {
            items,
            selected_id: None,
            next: page.next,
        }
    }
}

impl TodoList {
    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn selected(&self) -> Option<&Todo> {
        self.selected_id
            .as_deref()
            .and_then(|id| self.items.get(id))
    }

    fn select(&mut self, todo: Option<Todo>) {
        match todo {
            Some(todo) => {
                self.selected_id = Some(todo.id.clone());
                self.upsert(todo);
            }
            None => self.selected_id = None,
        }
    }

    fn upsert(&mut self, todo: Todo) {
        let should_insert = self
            .items
            .get(&todo.id)
            .is_none_or(|existing| todo.revision >= existing.revision);

        if should_insert {
            self.items.insert(todo.id.clone(), todo);
        }
    }

    fn remove(&mut self, id: &str) {
        self.items.remove(id);

        if self.selected_id.as_deref() == Some(id) {
            self.selected_id = None;
        }
    }

    fn apply_event(&mut self, event: TodoEvent) {
        match event {
            TodoEvent::Created(todo) | TodoEvent::Updated(todo) => self.upsert(todo),
            TodoEvent::Deleted(todo) => self.remove(&todo.id),
        }
    }

    fn ordered(&self, descending: bool) -> Vec<Todo> {
        if descending {
            self.items.values().rev().cloned().collect()
        } else {
            self.items.values().cloned().collect()
        }
    }
}

#[component]
pub fn App() -> Element {
    let client = use_client::<TodoApiClient>();
    let mut title = use_signal(String::new);
    let mut descending = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut tasks = use_signal(|| None::<Result<TodoList, String>>);

    let mut generation = use_signal(|| 0_u64);
    let link = use_host_link_state();
    let fetch_client = client.clone();

    use_effect(move || {
        let descending = descending();
        let requested = *generation.peek() + 1;
        generation.set(requested);

        if link() != HostLinkState::Connected {
            return;
        }

        let client = fetch_client.clone();
        tasks.set(None);

        spawn(async move {
            let result = client
                .list(PAGE_SIZE, descending, None)
                .await
                .map(TodoList::from)
                .map_err(|error| error.to_string());

            if requested == *generation.peek() {
                tasks.set(Some(result));
            }
        });
    });

    use_events::<TodoEvent>(move |event| {
        if let Some(Ok(list)) = tasks.write().as_mut() {
            list.apply_event(event);
        }
    });

    let result = tasks.read().clone();
    let selected = result
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .and_then(|list| list.selected().cloned());
    let create_client = client.clone();
    let more_client = client.clone();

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
                        if value.is_empty() || busy() {
                            return;
                        }

                        busy.set(true);
                        error.set(None);

                        match client.create(uuid::Uuid::new_v4().to_string(), value).await {
                            Ok(_) => title.set(String::new()),
                            Err(err) => error.set(Some(err.to_string())),
                        }

                        busy.set(false);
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
                    }
                }
                if let Some(message) = error() { p { class: "error", role: "alert", "{message}" } }
                match result {
                    None => rsx! { p { class: "empty", role: "status", "Loading your tasks…" } },
                    Some(Err(message)) => rsx! { p { class: "error", role: "alert", "Couldn’t load tasks: {message}" } },
                    Some(Ok(list)) if list.is_empty() && list.next.is_none() => rsx! { div { class: "empty",
                        h3 { "A clear slate." }
                        p { "Add your first task above. It will still be here after a refresh." }
                    } },
                    Some(Ok(list)) => {
                        let ordered = list.ordered(descending());

                        rsx! {
                            p { class: "count", "{ordered.len()} tasks loaded" }
                            ul {
                                for task in ordered {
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

                                                    async move {
                                                        busy.set(true);
                                                        error.set(None);

                                                        match client.complete(id.clone(), !completed).await {
                                                            Ok(_) => {}
                                                            Err(RpcError::Plugin(TodoError::NotFound)) => {
                                                                if let Some(Ok(list)) = tasks.write().as_mut() {
                                                                    list.remove(&id);
                                                                }

                                                                error.set(Some(TodoError::NotFound.to_string()));
                                                            }
                                                            Err(err) => error.set(Some(err.to_string())),
                                                        }

                                                        busy.set(false);
                                                    }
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
                                                        match client.get(id).await {
                                                            Ok(task) => {
                                                                if let Some(Ok(list)) = tasks.write().as_mut() {
                                                                    list.select(task);
                                                                }
                                                            }
                                                            Err(message) => error.set(Some(message.to_string())),
                                                        }
                                                    }
                                                }, "Details"
                                            }
                                            button { class: "delete", disabled: busy(), aria_label: "Delete {task.title}",
                                                onclick: move |_| {
                                                    let client = delete_client.clone();
                                                    let id = delete_id.clone();

                                                    async move {
                                                        busy.set(true);
                                                        error.set(None);

                                                        if let Err(err) = client.delete(id).await {
                                                            error.set(Some(err.to_string()));
                                                        }

                                                        busy.set(false);
                                                    }
                                                }, "Delete"
                                            }
                                        } }
                                    }
                                }
                            }

                            if let Some(next) = list.next {
                                button {
                                    class: "secondary",
                                    disabled: busy(),
                                    onclick: move |_| {
                                        let client = more_client.clone();
                                        let after = next.clone();
                                        let requested = *generation.peek();
                                        let order = descending();

                                        async move {
                                            busy.set(true);

                                            let page = client.list(PAGE_SIZE, order, Some(after)).await;

                                            busy.set(false);

                                            if requested != *generation.peek() {
                                                return;
                                            }

                                            match page {
                                                Ok(page) => {
                                                    if let Some(Ok(list)) = tasks.write().as_mut() {
                                                        list.next = page.next;

                                                        for item in page.items {
                                                            list.upsert(item);
                                                        }
                                                    }
                                                }
                                                Err(err) => error.set(Some(err.to_string())),
                                            }
                                        }
                                    },
                                    "Load more"
                                }
                            }
                        }
                    },
                }
            }
            if let Some(task) = selected {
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
