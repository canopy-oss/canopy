use std::{
    cell::RefCell,
    env, io,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use canopy_host_nsh::{HostController, PLUGIN_SURFACE_COMPONENT};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use nsh_core::{Command, JsonValue, platform::ColorScheme};
use nsh_platform_tui::{AppOptions, AppView, ColorDepth, NativeComponent, TerminalCapabilities};
use ratatui_core::{buffer::Buffer, layout::Rect, terminal::Terminal};
use ratatui_crossterm::CrosstermBackend;

mod input;

/// Errors returned by [`run_tui`].
#[derive(Debug, thiserror::Error)]
pub enum TuiError {
    #[error("failed to load shell bundle: {0}")]
    Bundle(#[from] anyhow::Error),
    #[error("terminal I/O error: {0}")]
    Io(#[from] io::Error),
}

fn tui_ui_sets() -> Vec<nsh_core::element::Registry> {
    vec![nsh_base::registry(), nsh_longbridge::registry()]
}

struct MountedSurface {
    id: u64,
    surface_id: String,
    view: Rc<RefCell<AppView>>,
    area: Rect,
}

#[derive(Default)]
struct SurfaceRegistry {
    next_id: u64,
    surfaces: Vec<MountedSurface>,
}

impl SurfaceRegistry {
    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn take(&mut self, slot_id: u64) -> Option<MountedSurface> {
        let pos = self.surfaces.iter().position(|entry| entry.id == slot_id)?;
        Some(self.surfaces.remove(pos))
    }

    fn drain_all(&mut self) -> Vec<MountedSurface> {
        std::mem::take(&mut self.surfaces)
    }

    fn mount(&mut self, slot_id: u64, surface_id: String, view: AppView) -> Option<MountedSurface> {
        let replaced = self.take(slot_id);

        self.surfaces.push(MountedSurface {
            id: slot_id,
            surface_id,
            view: Rc::new(RefCell::new(view)),
            area: Rect::default(),
        });

        replaced
    }

    fn set_area(&mut self, slot_id: u64, area: Rect) {
        if let Some(entry) = self.surfaces.iter_mut().find(|entry| entry.id == slot_id) {
            entry.area = area;
        }
    }

    fn area_of(&self, slot_id: u64) -> Rect {
        self.surfaces
            .iter()
            .find(|entry| entry.id == slot_id)
            .map(|entry| entry.area)
            .unwrap_or_default()
    }

    fn view_for(&self, slot_id: u64) -> Option<Rc<RefCell<AppView>>> {
        self.surfaces
            .iter()
            .find(|entry| entry.id == slot_id)
            .map(|entry| Rc::clone(&entry.view))
    }

    fn snapshot(&self) -> Vec<(u64, Rc<RefCell<AppView>>)> {
        self.surfaces
            .iter()
            .map(|entry| (entry.id, Rc::clone(&entry.view)))
            .collect()
    }

    fn surface_id_for(&self, slot_id: u64) -> Option<&str> {
        self.surfaces
            .iter()
            .find(|entry| entry.id == slot_id)
            .map(|entry| entry.surface_id.as_str())
    }

    fn hit_test(&self, col: u16, row: u16) -> Option<u64> {
        // Iterate in reverse so nested surfaces (mounted after their parent) win hit-testing.
        self.surfaces
            .iter()
            .rev()
            .find(|entry| contains(entry.area, col, row))
            .map(|entry| entry.id)
    }

    fn stop_all(registry: &Rc<RefCell<SurfaceRegistry>>) {
        let drained = registry.borrow_mut().drain_all();

        for entry in drained {
            entry.view.borrow_mut().stop();
        }
    }

    fn unmount(registry: &Rc<RefCell<SurfaceRegistry>>, slot_id: u64) {
        let removed = registry.borrow_mut().take(slot_id);

        if let Some(entry) = removed {
            entry.view.borrow_mut().stop();
        }
    }
}

fn register_plugin_surface(
    view: &mut AppView,
    controller: &Arc<HostController>,
    registry: &Rc<RefCell<SurfaceRegistry>>,
    capabilities: &TerminalCapabilities,
) -> Result<(), TuiError> {
    let surface_controller = Arc::clone(controller);
    let surface_registry = Rc::clone(registry);
    let surface_capabilities = capabilities.clone();

    view.register_component(
        PLUGIN_SURFACE_COMPONENT,
        Box::new(move || {
            Box::new(PluginSurface::new(
                Arc::clone(&surface_controller),
                Rc::clone(&surface_registry),
                surface_capabilities.clone(),
            ))
        }),
    )
    .map_err(|err| TuiError::Bundle(anyhow::anyhow!("{err}")))
}

struct PluginSurface {
    slot_id: u64,
    controller: Arc<HostController>,
    registry: Rc<RefCell<SurfaceRegistry>>,
    capabilities: TerminalCapabilities,
}

impl PluginSurface {
    fn new(
        controller: Arc<HostController>,
        registry: Rc<RefCell<SurfaceRegistry>>,
        capabilities: TerminalCapabilities,
    ) -> Self {
        let slot_id = registry.borrow_mut().allocate_id();

        Self {
            slot_id,
            controller,
            registry,
            capabilities,
        }
    }

    fn mount(&mut self, surface_id: &str) {
        if self.registry.borrow().surface_id_for(self.slot_id) == Some(surface_id) {
            return;
        }

        SurfaceRegistry::unmount(&self.registry, self.slot_id);

        let Some(prepared) = self.controller.surface(surface_id) else {
            return;
        };

        let mut options = AppOptions::default();
        options.appearance = prepared.appearance;
        options.capabilities = self.capabilities.clone();
        options.ui_sets = tui_ui_sets();
        options.host = prepared.host_channel;
        options.assets = Some(prepared.assets);

        let mut view = AppView::new(options);

        if register_plugin_surface(
            &mut view,
            &self.controller,
            &self.registry,
            &self.capabilities,
        )
        .is_err()
        {
            return;
        }

        if view.load(prepared.bundle).is_ok() {
            let replaced =
                self.registry
                    .borrow_mut()
                    .mount(self.slot_id, surface_id.to_owned(), view);

            if let Some(entry) = replaced {
                entry.view.borrow_mut().stop();
            }
        }
    }

    fn unmount(&mut self) {
        SurfaceRegistry::unmount(&self.registry, self.slot_id);
    }
}

impl Drop for PluginSurface {
    fn drop(&mut self) {
        self.unmount();
    }
}

impl NativeComponent for PluginSurface {
    fn render(&mut self, area: Rect, _buffer: &mut Buffer) {
        self.registry.borrow_mut().set_area(self.slot_id, area);
    }

    fn set_props(&mut self, props: &[(Arc<str>, Option<JsonValue>)]) {
        for (name, value) in props {
            if name.as_ref() != "surfaceId" {
                continue;
            }

            match value.as_ref().and_then(JsonValue::as_str) {
                Some(surface_id) if !surface_id.is_empty() => self.mount(surface_id),
                _ => self.unmount(),
            }
        }
    }

    fn command(&mut self, _command: &Command) -> bool {
        false
    }
}

fn detect_color_depth() -> ColorDepth {
    if env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return ColorDepth::Monochrome;
    }

    if let Ok(colorterm) = env::var("COLORTERM") {
        let lower = colorterm.to_ascii_lowercase();

        if lower.contains("truecolor") || lower.contains("24bit") {
            return ColorDepth::TrueColor;
        }
    }

    if let Ok(term) = env::var("TERM") {
        let lower = term.to_ascii_lowercase();

        if lower.contains("256color") || lower.contains("direct") {
            return ColorDepth::Ansi256;
        }

        if lower == "dumb" {
            return ColorDepth::Monochrome;
        }
    }

    ColorDepth::Ansi16
}

fn detect_color_scheme() -> ColorScheme {
    if let Ok(colorfgbg) = env::var("COLORFGBG")
        && let Some(bg) = colorfgbg.rsplit(';').next()
        && let Ok(code) = bg.trim().parse::<u8>()
        && matches!(code, 7 | 15)
    {
        return ColorScheme::Light;
    }

    ColorScheme::Dark
}

fn detect_terminal_capabilities() -> TerminalCapabilities {
    let mut capabilities = TerminalCapabilities::default();
    capabilities.colors = detect_color_depth();
    capabilities.background = detect_color_scheme();

    capabilities
}

/// Runs the Canopy terminal UI using the shared NSH shell bundle and [`HostController`].
pub async fn run_tui(controller: Arc<HostController>) -> Result<(), TuiError> {
    enable_raw_mode()?;

    let capabilities = detect_terminal_capabilities();

    let mut stdout = io::stdout();

    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let registry = Rc::new(RefCell::new(SurfaceRegistry::default()));

    let mut shell_options = AppOptions::default();
    shell_options.appearance = controller.appearance();
    shell_options.capabilities = capabilities.clone();
    shell_options.ui_sets = tui_ui_sets();
    shell_options.host = controller.shell_channel();

    let mut shell_view = AppView::new(shell_options);

    let init_result = (|| -> Result<(), TuiError> {
        register_plugin_surface(&mut shell_view, &controller, &registry, &capabilities)?;

        let bundle = controller.shell_bundle()?;
        shell_view.load(bundle)?;
        shell_view.set_focused(true);

        Ok(())
    })();

    let loop_result = match init_result {
        Err(err) => Err(err),
        Ok(()) => {
            // `None` focuses the shell chrome (rail, top bar, login); `Some(slot_id)` focuses a plugin surface.
            let mut focused_slot: Option<u64> = None;

            (async {
                const POLL_INTERVAL: Duration = Duration::from_millis(16);

                loop {
                    let appearance = controller.appearance();
                    shell_view.set_appearance(appearance);

                    for (_, view) in registry.borrow().snapshot() {
                        view.borrow_mut().set_appearance(appearance);
                    }

                    terminal.draw(|frame| {
                        shell_view.render(frame, frame.area());

                        let mut rendered_ids: Vec<u64> = Vec::new();

                        loop {
                            let pending: Vec<(u64, Rc<RefCell<AppView>>)> = registry
                                .borrow()
                                .snapshot()
                                .into_iter()
                                .filter(|(id, _)| !rendered_ids.contains(id))
                                .collect();

                            if pending.is_empty() {
                                break;
                            }

                            for (id, view) in pending {
                                rendered_ids.push(id);
                                let area = registry.borrow().area_of(id);

                                if !area.is_empty() {
                                    view.borrow_mut().render(frame, area);
                                }
                            }
                        }
                    })?;

                    if shell_view.exit_requested() {
                        break;
                    }

                    // Reconcile focus if a previously focused surface was unmounted.
                    if let Some(slot) = focused_slot
                        && !registry
                            .borrow()
                            .surfaces
                            .iter()
                            .any(|entry| entry.id == slot)
                    {
                        focused_slot = None;
                        shell_view.set_focused(true);
                    }

                    let now = Instant::now();
                    let mut wait = POLL_INTERVAL;

                    if let Some(due) = shell_view.next_frame_deadline() {
                        wait = wait.min(due.saturating_duration_since(now));
                    }

                    for (_, view) in registry.borrow().snapshot() {
                        if let Some(due) = view.borrow().next_frame_deadline() {
                            wait = wait.min(due.saturating_duration_since(now));
                        }
                    }

                    if event::poll(wait)? {
                        let ev = event::read()?;

                        if let Event::Key(key) = &ev
                            && key.kind == KeyEventKind::Press
                        {
                            if key.modifiers.contains(KeyModifiers::CONTROL)
                                && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('c'))
                            {
                                break;
                            }

                            if key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::ALT)
                            {
                                let snapshot = registry.borrow().snapshot();
                                let mut order: Vec<Option<u64>> = vec![None];
                                order.extend(snapshot.iter().map(|(id, _)| Some(*id)));

                                let next_idx = order
                                    .iter()
                                    .position(|slot| *slot == focused_slot)
                                    .map_or(0, |idx| (idx + 1) % order.len());

                                focused_slot = order[next_idx];
                                shell_view.set_focused(focused_slot.is_none());

                                for (id, view) in snapshot {
                                    view.borrow_mut().set_focused(Some(id) == focused_slot);
                                }

                                continue;
                            }
                        }

                        if let Event::Mouse(mouse) = &ev {
                            let target = registry.borrow().hit_test(mouse.column, mouse.row);

                            if target != focused_slot {
                                focused_slot = target;
                                shell_view.set_focused(focused_slot.is_none());

                                for (id, view) in registry.borrow().snapshot() {
                                    view.borrow_mut().set_focused(Some(id) == focused_slot);
                                }
                            }
                        }

                        if let Some(translated) = input::translate_event(ev) {
                            match focused_slot {
                                Some(slot) => {
                                    let target_view = registry.borrow().view_for(slot);

                                    if let Some(view) = target_view {
                                        view.borrow_mut().handle(translated);
                                    } else {
                                        shell_view.handle(translated);
                                    }
                                }
                                None => {
                                    shell_view.handle(translated);
                                }
                            }
                        }
                    }
                }

                Ok::<(), TuiError>(())
            })
            .await
        }
    };

    SurfaceRegistry::stop_all(&registry);
    shell_view.stop();

    disable_raw_mode()?;

    execute!(
        terminal.backend_mut(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    )?;

    terminal.show_cursor()?;

    loop_result
}

fn contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Mutex};

    use canopy_host_nsh::ThemeId;
    use nsh_platform_tui::Bundle;
    use ratatui_core::{
        backend::TestBackend,
        layout::{Constraint, Direction, Layout},
    };
    use serde_json::{Map, Value, json};

    use super::*;
    use crate::build::{BuildRequest, PluginBuildService};

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut lines = Vec::new();

        for y in 0..buf.area.height {
            let mut row = String::new();

            for x in 0..buf.area.width {
                row.push_str(buf[(x, y)].symbol());
            }

            let trimmed = row.trim_end();

            if !trimmed.is_empty() {
                lines.push(trimmed.to_owned());
            }
        }

        lines.join("\n")
    }

    #[tokio::test]
    async fn renders_workspace_and_todo_nsh_packages_with_host_rpc_and_theme() {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();

        let temp = tempfile::tempdir().unwrap();
        let builder = PluginBuildService::new();

        let ws_dir = temp.path().join("workspace.plugin");

        builder
            .build(&BuildRequest {
                manifest_path: Some(repo_root.join("plugins/workspace/package.json")),
                output: Some(ws_dir.clone()),
            })
            .await
            .unwrap();

        let todo_dir = temp.path().join("todo.plugin");

        builder
            .build(&BuildRequest {
                manifest_path: Some(repo_root.join("plugins/todo/package.json")),
                output: Some(todo_dir.clone()),
            })
            .await
            .unwrap();

        let ws_source = std::fs::read_to_string(ws_dir.join("files/frontend.js")).unwrap();
        let caps = canopy_host_nsh::capabilities_json(canopy_host_nsh::DEFAULT_PLUGIN_CAPABILITIES);
        let ws_bundle = Bundle::source(ws_source)
            .with_capabilities_json(Some(&caps))
            .unwrap();

        let todo_source = std::fs::read_to_string(todo_dir.join("files/frontend.js")).unwrap();
        let todo_bundle = Bundle::source(todo_source)
            .with_capabilities_json(Some(&caps))
            .unwrap();

        let mut ws_options = AppOptions::default();
        ws_options.ui_sets = tui_ui_sets();

        let mut ws_view = AppView::new(ws_options);
        let ws_errors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let ws_err_sink = ws_errors.clone();

        ws_view.on_error(move |msg| {
            ws_err_sink.lock().unwrap().push(msg.to_owned());
        });

        let ws_host = ws_view.host();
        let mut ws_params = Map::new();
        ws_params.insert("instanceId".into(), json!("ws-1"));
        ws_params.insert("tenant".into(), json!({ "slug": "acme", "name": "Acme" }));
        ws_params.insert("theme".into(), ThemeId::Green.preset().to_json());
        ws_host.set_params(ws_params);

        ws_host.handle("canopy.rpc", |call| {
            let func = call
                .data()
                .get("function")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();

            match func.as_str() {
                "allowed_workspace_plugins" => {
                    call.resolve(json!([{ "name": "@canopy/plugin-todo", "version": "1.0.0", "label": "Todo List" }]));
                }
                "list_folders" => {
                    call.resolve(json!([]));
                }
                "list_workspaces" => {
                    call.resolve(json!([{
                        "name": "NSH Launch Checklist",
                        "plugin": {
                            "instance_id": "todo-1",
                            "name": "@canopy/plugin-todo",
                            "version": "1.0.0"
                        },
                        "created_at": "2026-12-17T00:00:00Z"
                    }]));
                }
                other => call.reject(format!("unexpected workspace RPC: {other}")),
            }
        });

        ws_view.load(ws_bundle).unwrap();
        let _ = ws_host.send("canopy.linkState", json!({ "state": "connected" }));

        let mut todo_options = AppOptions::default();
        todo_options.ui_sets = tui_ui_sets();

        let mut todo_view = AppView::new(todo_options);
        let todo_errors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let todo_err_sink = todo_errors.clone();

        todo_view.on_error(move |msg| {
            todo_err_sink.lock().unwrap().push(msg.to_owned());
        });

        let todo_host = todo_view.host();
        let mut todo_params = Map::new();
        todo_params.insert("theme".into(), ThemeId::Green.preset().to_json());
        todo_host.set_params(todo_params);

        todo_host.handle("canopy.rpc", |call| {
            let func = call
                .data()
                .get("function")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();

            match func.as_str() {
                "list" => {
                    call.resolve(json!([{
                        "id": "task-1",
                        "title": "Ditch WASM for NSH + QuickJS",
                        "completed": true,
                        "revision": 2,
                        "created_at": "2026-12-17T00:00:00Z",
                        "updated_at": "2026-12-17T00:00:00Z"
                    }]));
                }
                other => call.reject(format!("unexpected todo RPC: {other}")),
            }
        });

        todo_view.load(todo_bundle).unwrap();
        let _ = todo_host.send("canopy.linkState", json!({ "state": "connected" }));

        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);

        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;

            terminal
                .draw(|frame| {
                    let panes = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
                        .split(frame.area());

                    ws_view.render(frame, panes[0]);
                    todo_view.render(frame, panes[1]);
                })
                .unwrap();

            let text = buffer_text(&terminal);

            if text.contains("Acme")
                && text.contains("NSH Launch Checklist")
                && text.contains("Ditch WASM for NSH + QuickJS")
            {
                break;
            }
        }

        let _ = ws_host.send("canopy.theme", ThemeId::Neutral.preset().to_json());
        let _ = todo_host.send("canopy.theme", ThemeId::Neutral.preset().to_json());

        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(20)).await;

            terminal
                .draw(|frame| {
                    let panes = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
                        .split(frame.area());

                    ws_view.render(frame, panes[0]);
                    todo_view.render(frame, panes[1]);
                })
                .unwrap();
        }

        let screen = buffer_text(&terminal);

        ws_view.stop();
        todo_view.stop();

        assert!(
            ws_errors.lock().unwrap().is_empty(),
            "workspace JS errors: {:?}",
            ws_errors.lock().unwrap(),
        );

        assert!(
            todo_errors.lock().unwrap().is_empty(),
            "todo JS errors: {:?}",
            todo_errors.lock().unwrap(),
        );

        assert!(
            screen.contains("Acme"),
            "missing workspace header in TUI buffer:\n{screen}",
        );

        assert!(
            screen.contains("NSH Launch Checklist"),
            "missing workspace entry in TUI buffer:\n{screen}",
        );

        assert!(
            screen.contains("Ditch WASM for NSH + QuickJS"),
            "missing todo item in TUI buffer:\n{screen}",
        );
    }

    fn format_screen(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let w = buf.area.width as usize;
        let mut out = String::new();
        out.push_str(&format!("   +{}+\n", "-".repeat(w)));

        for y in 0..buf.area.height {
            let mut row = String::new();

            for x in 0..buf.area.width {
                row.push_str(buf[(x, y)].symbol());
            }

            out.push_str(&format!("{y:2} |{row}|\n"));
        }

        out.push_str(&format!("   +{}+\n", "-".repeat(w)));
        out
    }

    struct StubSurface {
        slot_id: String,
        areas: Rc<RefCell<std::collections::HashMap<String, Rect>>>,
    }

    impl NativeComponent for StubSurface {
        fn render(&mut self, area: Rect, _buffer: &mut Buffer) {
            self.areas.borrow_mut().insert(self.slot_id.clone(), area);
        }

        fn set_props(&mut self, props: &[(Arc<str>, Option<JsonValue>)]) {
            for (name, value) in props {
                if name.as_ref() == "surfaceId"
                    && let Some(id) = value.as_ref().and_then(JsonValue::as_str)
                {
                    self.slot_id = id.to_owned();
                }
            }
        }

        fn command(&mut self, _command: &Command) -> bool {
            false
        }
    }

    #[test]
    fn surface_registry_stop_all_does_not_hold_borrow_while_stopping() {
        let registry = Rc::new(RefCell::new(SurfaceRegistry::default()));
        SurfaceRegistry::stop_all(&registry);
        assert!(registry.borrow().surfaces.is_empty());
    }

    #[tokio::test]
    async fn renders_shell_workspace_and_chat_compactly_in_terminal() {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();

        let temp = tempfile::tempdir().unwrap();
        let builder = PluginBuildService::new();

        let ws_dir = temp.path().join("workspace.plugin");
        builder
            .build(&BuildRequest {
                manifest_path: Some(repo_root.join("plugins/workspace/package.json")),
                output: Some(ws_dir.clone()),
            })
            .await
            .unwrap();

        let chat_dir = temp.path().join("chat.plugin");
        builder
            .build(&BuildRequest {
                manifest_path: Some(repo_root.join("plugins/chat/package.json")),
                output: Some(chat_dir.clone()),
            })
            .await
            .unwrap();

        let todo_dir = temp.path().join("todo.plugin");
        builder
            .build(&BuildRequest {
                manifest_path: Some(repo_root.join("plugins/todo/package.json")),
                output: Some(todo_dir.clone()),
            })
            .await
            .unwrap();

        let doc_dir = temp.path().join("document.plugin");
        builder
            .build(&BuildRequest {
                manifest_path: Some(repo_root.join("plugins/document/package.json")),
                output: Some(doc_dir.clone()),
            })
            .await
            .unwrap();

        let areas: Rc<RefCell<std::collections::HashMap<String, Rect>>> =
            Rc::new(RefCell::new(std::collections::HashMap::new()));

        let register_stub =
            |view: &mut AppView, areas: &Rc<RefCell<std::collections::HashMap<String, Rect>>>| {
                let areas_clone = Rc::clone(areas);
                view.register_component(
                    PLUGIN_SURFACE_COMPONENT,
                    Box::new(move || {
                        Box::new(StubSurface {
                            slot_id: String::new(),
                            areas: Rc::clone(&areas_clone),
                        })
                    }),
                )
                .unwrap();
            };

        let shell_caps = canopy_host_nsh::capabilities_json(canopy_host_nsh::SHELL_CAPABILITIES);
        let shell_bundle = Bundle::source(canopy_host_nsh::SHELL_JS.to_owned())
            .with_capabilities_json(Some(&shell_caps))
            .unwrap();

        let mut shell_opts = AppOptions::default();
        shell_opts.ui_sets = tui_ui_sets();
        let mut shell_view = AppView::new(shell_opts);
        register_stub(&mut shell_view, &areas);

        let shell_host = shell_view.host();
        let mut shell_params = Map::new();
        shell_params.insert("theme".into(), ThemeId::Green.preset().to_json());
        shell_host.set_params(shell_params);
        shell_view.load(shell_bundle).unwrap();
        let _ = shell_host.send(
            "canopy.shell.state",
            json!({
                "mode": "ready",
                "fixedServer": false,
                "selectedProfile": "acme",
                "rootSurfaceId": "root-ws",
                "profiles": [{
                    "name": "acme",
                    "label": "Acme",
                    "server": "http://localhost:3000",
                    "status": "signed-in"
                }],
                "currentUser": {
                    "id": "u-alice",
                    "displayName": "Alice Anderson",
                    "email": "alice@example.test",
                    "kind": "human"
                },
                "themeId": "green",
                "themeAppearance": "dark",
                "themeDensity": "default",
                "themeRadius": "default",
                "themeFontSize": 16,
                "themes": []
            }),
        );

        let caps = canopy_host_nsh::capabilities_json(canopy_host_nsh::DEFAULT_PLUGIN_CAPABILITIES);

        let ws_source = std::fs::read_to_string(ws_dir.join("files/frontend.js")).unwrap();
        let ws_bundle = Bundle::source(ws_source)
            .with_capabilities_json(Some(&caps))
            .unwrap();
        let mut ws_opts = AppOptions::default();
        ws_opts.ui_sets = tui_ui_sets();
        let mut ws_view = AppView::new(ws_opts);
        register_stub(&mut ws_view, &areas);

        let ws_host = ws_view.host();
        let mut ws_params = Map::new();
        ws_params.insert("instanceId".into(), json!("ws-1"));
        ws_params.insert("tenant".into(), json!({ "slug": "acme", "name": "Acme" }));
        ws_params.insert("theme".into(), ThemeId::Green.preset().to_json());
        ws_host.set_params(ws_params);
        ws_host.handle("canopy.mountSurface", |call| {
            let instance_id = call
                .data()
                .get("instanceId")
                .and_then(Value::as_str)
                .unwrap_or("child")
                .to_owned();
            call.resolve(json!({ "surfaceId": instance_id }));
        });
        ws_host.handle("canopy.rpc", |call| {
            let func = call
                .data()
                .get("function")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            match func.as_str() {
                "allowed_workspace_plugins" => call.resolve(json!([
                    { "name": "@canopy/plugin-chat", "version": "1.0.0", "label": "Chat" }
                ])),
                "list_folders" => call.resolve(json!([{ "id": "f-1", "name": "Custom Spaces", "created_at": "2026-12-17T00:00:00Z" }])),
                "list_workspaces" => call.resolve(json!([
                    {
                        "name": "Release Approvals",
                        "plugin": { "instance_id": "chat-1", "name": "@canopy/plugin-chat", "version": "1.0.0" },
                        "created_at": "2026-12-17T00:00:00Z"
                    },
                    {
                        "name": "engineering",
                        "plugin": { "instance_id": "chat-2", "name": "@canopy/plugin-chat", "version": "1.0.0" },
                        "created_at": "2026-12-17T00:00:01Z"
                    },
                    {
                        "name": "Live Ops + Chat",
                        "folder_id": "f-1",
                        "plugin": { "instance_id": "chat-3", "name": "@canopy/plugin-chat", "version": "1.0.0" },
                        "created_at": "2026-12-17T00:00:02Z"
                    }
                ])),
                other => call.reject(format!("unexpected ws rpc: {other}")),
            }
        });
        ws_view.load(ws_bundle).unwrap();

        // Render once at 120x32 so SplitView measures non-compact width before workspace connects and auto-selects.
        {
            let mut warmup = Terminal::new(TestBackend::new(120, 32)).unwrap();

            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                warmup
                    .draw(|frame| {
                        shell_view.render(frame, frame.area());
                        let ws_area = areas.borrow().get("root-ws").copied().unwrap_or_default();

                        if !ws_area.is_empty() {
                            ws_view.render(frame, ws_area);
                        }
                    })
                    .unwrap();
            }
        }

        let _ = ws_host.send("canopy.linkState", json!({ "state": "connected" }));

        let chat_source = std::fs::read_to_string(chat_dir.join("files/frontend.js")).unwrap();
        let chat_bundle = Bundle::source(chat_source)
            .with_capabilities_json(Some(&caps))
            .unwrap();
        let mut chat_opts = AppOptions::default();
        chat_opts.ui_sets = tui_ui_sets();
        let mut chat_view = AppView::new(chat_opts);
        register_stub(&mut chat_view, &areas);

        let chat_host = chat_view.host();
        let mut chat_params = Map::new();
        chat_params.insert("instanceId".into(), json!("chat-1"));
        chat_params.insert("theme".into(), ThemeId::Green.preset().to_json());
        chat_host.set_params(chat_params);
        chat_host.handle("canopy.resolveUsers", |call| {
            call.resolve(json!({
                "users": {
                    "u-alice": { "id": "u-alice", "displayName": "Alice Anderson", "email": "alice@example.test", "kind": "human" },
                    "u-deploy": { "id": "u-deploy", "displayName": "Deploy", "email": null, "kind": "agent" }
                }
            }));
        });
        chat_host.handle("canopy.rpc", |call| {
            let func = call
                .data()
                .get("function")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            match func.as_str() {
                "allowed_tab_plugins" => call.resolve(json!([
                    { "name": "@canopy/plugin-document", "version": "1.0.0", "label": "Document" }
                ])),
                "list_tabs" => call.resolve(json!([
                    { "name": "Deploy History", "plugin": { "instance_id": "doc-1", "name": "@canopy/plugin-document", "version": "1.0.0" }, "created_at": "2026-12-17T00:00:00Z" }
                ])),
                "list_agent_statuses" => call.resolve(json!([])),
                "list_messages" => call.resolve(json!({
                    "messages": [
                        {
                            "id": "m-1",
                            "author_id": "u-alice",
                            "author_kind": "human",
                            "body": "Canary looks solid. @Deploy prepare production promotion for v2.4.0 and request sign-off.",
                            "content": { "type": "text" },
                            "mention_ids": ["u-deploy"],
                            "reactions": { "🚀": ["u-alice"] },
                            "reply_count": 2,
                            "reply_author_ids": ["u-deploy"],
                            "last_reply_at": "2026-12-26T18:05:00Z",
                            "subscribed_agent_ids": ["u-deploy"],
                            "thread_id": null,
                            "created_at": "2026-12-26T18:00:00Z",
                            "edited_at": null
                        },
                        {
                            "id": "m-2",
                            "author_id": "u-deploy",
                            "author_kind": "agent",
                            "body": "Pre-flight checks passed across 18 migrations. Ready once 2 engineers approve.",
                            "content": { "type": "text" },
                            "mention_ids": [],
                            "reactions": {},
                            "reply_count": 0,
                            "reply_author_ids": [],
                            "last_reply_at": null,
                            "subscribed_agent_ids": [],
                            "thread_id": null,
                            "created_at": "2026-12-26T18:01:00Z",
                            "edited_at": null
                        }
                    ],
                    "next_cursor": null
                })),
                other => call.reject(format!("unexpected chat rpc: {other}")),
            }
        });
        chat_view.load(chat_bundle).unwrap();
        let _ = chat_host.send("canopy.linkState", json!({ "state": "connected" }));

        for (w, h) in [(120u16, 32u16), (100, 28), (80, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut frames = 0usize;

            while Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(25)).await;
                frames += 1;

                terminal
                    .draw(|frame| {
                        shell_view.render(frame, frame.area());

                        let ws_area = areas.borrow().get("root-ws").copied().unwrap_or_default();

                        if !ws_area.is_empty() {
                            ws_view.render(frame, ws_area);
                        }

                        let chat_area = areas.borrow().get("chat-1").copied().unwrap_or_default();

                        if !chat_area.is_empty() {
                            chat_view.render(frame, chat_area);
                        }
                    })
                    .unwrap();

                let text = buffer_text(&terminal);

                if frames >= 6
                    && text.contains("Release Approvals")
                    && text.contains("Pre-flight checks passed")
                    && text.contains("Deploy History")
                {
                    break;
                }
            }

            let screen = format_screen(&terminal);
            println!("=== SHELL + WORKSPACE + CHAT ({w}x{h}) ===\n{screen}");

            assert!(
                !screen.contains("││"),
                "double border found at {w}x{h}:\n{screen}"
            );

            assert!(
                !screen.contains("Create fol"),
                "expanded icon label in sidebar at {w}x{h}:\n{screen}"
            );

            assert!(
                !screen.contains("Insert into"),
                "expanded insert label in composer at {w}x{h}:\n{screen}"
            );

            assert!(
                !screen.contains("Add emoji"),
                "expanded emoji label in composer at {w}x{h}:\n{screen}"
            );

            assert!(
                !screen.contains("Add wo"),
                "expanded rail add label at {w}x{h}:\n{screen}"
            );

            assert!(
                screen.contains("Pre-flight checks passed"),
                "chat pane missing at {w}x{h}:\n{screen}"
            );
        }

        // Also inspect Todo plugin rendering at 120x28.
        let todo_source = std::fs::read_to_string(todo_dir.join("files/frontend.js")).unwrap();
        let todo_bundle = Bundle::source(todo_source)
            .with_capabilities_json(Some(&caps))
            .unwrap();
        let mut todo_opts = AppOptions::default();
        todo_opts.ui_sets = tui_ui_sets();
        let mut todo_view = AppView::new(todo_opts);
        let todo_host = todo_view.host();
        let mut todo_params = Map::new();
        todo_params.insert("theme".into(), ThemeId::Green.preset().to_json());
        todo_host.set_params(todo_params);
        todo_host.handle("canopy.resolveUsers", |call| {
            call.resolve(json!({
                "users": {
                    "u-alice": { "id": "u-alice", "displayName": "Alice", "email": null, "kind": "human" }
                }
            }));
        });
        todo_host.handle("canopy.rpc", |call| {
            let func = call
                .data()
                .get("function")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            match func.as_str() {
                "list" => call.resolve(json!([
                    { "id": "t-1", "title": "Verify TUI spacing on 80x24 and 120x32", "completed": true, "assignee_id": "u-alice", "revision": 1, "created_at": "2026-12-26T00:00:00Z", "updated_at": "2026-12-26T00:00:00Z" },
                    { "id": "t-2", "title": "Ship clean terminal layout without breaking desktop", "completed": false, "assignee_id": "u-alice", "revision": 1, "created_at": "2026-12-26T00:00:00Z", "updated_at": "2026-12-26T00:00:00Z" }
                ])),
                other => call.reject(format!("unexpected todo rpc: {other}")),
            }
        });
        todo_view.load(todo_bundle).unwrap();
        let _ = todo_host.send("canopy.linkState", json!({ "state": "connected" }));

        let mut todo_term = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut frames = 0usize;

        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
            frames += 1;
            todo_term
                .draw(|frame| {
                    shell_view.render(frame, frame.area());
                    let ws_area = areas.borrow().get("root-ws").copied().unwrap_or_default();
                    if !ws_area.is_empty() {
                        ws_view.render(frame, ws_area);
                    }
                    let detail_area = areas.borrow().get("chat-1").copied().unwrap_or_default();
                    if !detail_area.is_empty() {
                        todo_view.render(frame, detail_area);
                    }
                })
                .unwrap();
            if frames >= 6 && buffer_text(&todo_term).contains("Ship clean terminal layout") {
                break;
            }
        }

        let todo_screen = format_screen(&todo_term);
        println!("=== SHELL + WORKSPACE + TODO (120x24) ===\n{todo_screen}");
        assert!(todo_screen.contains("Ship clean terminal layout"));

        // Also inspect Document plugin rendering at 120x26 and verify no JS errors or stuck loading.
        let doc_source = std::fs::read_to_string(doc_dir.join("files/frontend.js")).unwrap();
        let doc_bundle = Bundle::source(doc_source)
            .with_capabilities_json(Some(&caps))
            .unwrap();
        let mut doc_opts = AppOptions::default();
        doc_opts.ui_sets = tui_ui_sets();
        let mut doc_view = AppView::new(doc_opts);
        let doc_errors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let doc_err_sink = doc_errors.clone();
        doc_view.on_error(move |msg| {
            doc_err_sink.lock().unwrap().push(msg.to_owned());
        });

        let doc_host = doc_view.host();
        let mut doc_params = Map::new();
        doc_params.insert("instanceId".into(), json!("doc-1"));
        doc_params.insert("theme".into(), ThemeId::Green.preset().to_json());
        doc_params.insert(
            "currentUser".into(),
            json!({ "id": "u-alice", "displayName": "Alice Anderson", "email": "alice@example.test", "kind": "human" }),
        );
        doc_host.set_params(doc_params);
        doc_host.handle("canopy.rpc", |call| {
            let func = call
                .data()
                .get("function")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            match func.as_str() {
                "open_document" => {
                    call.resolve(json!({ "objectId": "00000000-0000-0000-0000-000000000001" }))
                }
                "list_comments" => call.resolve(json!({ "comments": [], "next_cursor": null })),
                "list_agent_statuses" => call.resolve(json!([])),
                other => call.reject(format!("unexpected doc rpc: {other}")),
            }
        });
        doc_host.handle("canopy.live.open", |call| {
            let handle_id = call
                .data()
                .get("handleId")
                .and_then(Value::as_str)
                .unwrap_or("h-1")
                .to_owned();
            call.resolve(json!({
                "handleId": handle_id,
                "objectId": "00000000-0000-0000-0000-000000000001",
                "snapshot": {
                    "meta": { "title": "Release v2.4 RFC" },
                    "body": "# Release Plan\n\nAll pre-flight checks passed across 18 migrations."
                },
                "syncState": "synced",
                "writable": true,
                "pendingWrites": false,
                "canUndo": false,
                "canRedo": false,
                "presence": {}
            }));
        });
        doc_host.handle("canopy.live.presence", |call| {
            call.resolve(json!({ "ok": true }));
        });
        doc_host.handle("canopy.live.close", |call| {
            call.resolve(json!({ "ok": true }));
        });
        doc_view.load(doc_bundle).unwrap();
        let _ = doc_host.send("canopy.linkState", json!({ "state": "connected" }));

        let mut doc_term = Terminal::new(TestBackend::new(120, 26)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);

        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
            doc_term
                .draw(|frame| {
                    shell_view.render(frame, frame.area());
                    let ws_area = areas.borrow().get("root-ws").copied().unwrap_or_default();
                    if !ws_area.is_empty() {
                        ws_view.render(frame, ws_area);
                    }
                    let detail_area = areas.borrow().get("chat-1").copied().unwrap_or_default();
                    if !detail_area.is_empty() {
                        doc_view.render(frame, detail_area);
                    }
                })
                .unwrap();
            if buffer_text(&doc_term).contains("All pre-flight checks passed") {
                break;
            }
        }

        let doc_screen = format_screen(&doc_term);
        let doc_js_errors = doc_errors.lock().unwrap().clone();

        assert!(
            doc_js_errors.is_empty(),
            "document surface emitted JS errors: {doc_js_errors:?}",
        );

        assert!(
            doc_screen.contains("All pre-flight checks passed"),
            "document body missing at 120x26:\n{doc_screen}",
        );

        assert!(
            !doc_screen.contains("Opening live document"),
            "document remained stuck loading at 120x26:\n{doc_screen}",
        );

        doc_view.stop();
        todo_view.stop();
        chat_view.stop();
        ws_view.stop();
        shell_view.stop();
    }

    #[tokio::test]
    async fn document_plugin_shows_error_instead_of_hanging_when_live_open_fails() {
        let workspace_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root");

        let temp = tempfile::tempdir().unwrap();
        let doc_dir = temp.path().join("document.plugin");
        let builder = PluginBuildService::new();

        builder
            .build(&BuildRequest {
                manifest_path: Some(workspace_root.join("plugins/document/package.json")),
                output: Some(doc_dir.clone()),
            })
            .await
            .unwrap();

        let caps = canopy_host_nsh::capabilities_json(canopy_host_nsh::DEFAULT_PLUGIN_CAPABILITIES);
        let doc_source = std::fs::read_to_string(doc_dir.join("files/frontend.js")).unwrap();

        let doc_bundle = Bundle::source(doc_source)
            .with_capabilities_json(Some(&caps))
            .unwrap();

        let mut doc_opts = AppOptions::default();
        doc_opts.ui_sets = tui_ui_sets();

        let mut doc_view = AppView::new(doc_opts);
        let doc_errors: Arc<std::sync::Mutex<Vec<String>>> =
            Arc::new(std::sync::Mutex::new(vec![]));
        let doc_errors_cb = Arc::clone(&doc_errors);

        doc_view.on_error(move |err| {
            doc_errors_cb.lock().unwrap().push(err.to_owned());
        });

        let doc_host = doc_view.host();
        let mut doc_params = Map::new();
        doc_params.insert("theme".into(), ThemeId::Green.preset().to_json());
        doc_params.insert("linkState".into(), json!("connected"));
        doc_params.insert(
            "currentUser".into(),
            json!({
                "id": "00000000-0000-0000-0000-000000000001",
                "displayName": "Alice",
                "email": "alice@acme.dev",
                "kind": "human",
                "role": "owner",
                "status": "active"
            }),
        );
        doc_host.set_params(doc_params);

        doc_host.handle("canopy.users.get", |call| {
            call.resolve(json!({ "users": [] }));
        });

        doc_host.handle("canopy.users.list", |call| {
            call.resolve(json!({ "users": [], "nextCursor": null }));
        });

        doc_host.handle("canopy.rpc", |call| {
            let func = call
                .data()
                .get("function")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();

            match func.as_str() {
                "open_document" => {
                    call.resolve(json!({ "objectId": "00000000-0000-0000-0000-000000000001" }))
                }
                "list_comments" => call.resolve(json!({ "comments": [], "next_cursor": null })),
                "list_agent_statuses" => call.resolve(json!([])),
                other => call.reject(format!("unexpected doc rpc: {other}")),
            }
        });

        doc_host.handle("canopy.live.open", |call| {
            call.reject("authentication required");
        });

        doc_host.handle("canopy.live.close", |call| {
            call.resolve(json!({ "ok": true }));
        });

        doc_view.load(doc_bundle).unwrap();

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);

        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;

            terminal
                .draw(|frame| {
                    doc_view.render(frame, frame.area());
                })
                .unwrap();

            if buffer_text(&terminal).contains("authentication required") {
                break;
            }
        }

        let screen = format_screen(&terminal);
        let js_errors = doc_errors.lock().unwrap().clone();

        assert!(
            js_errors.is_empty(),
            "document surface emitted uncaught JS errors: {js_errors:?}",
        );

        assert!(
            screen.contains("authentication required"),
            "expected live open error to be rendered:\n{screen}",
        );

        assert!(
            !screen.contains("Opening live document"),
            "document remained stuck on loading spinner after error:\n{screen}",
        );

        doc_view.stop();
    }
}
