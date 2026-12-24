use std::{
    cell::RefCell,
    io,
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
use nsh_core::{
    Command, JsonValue,
    image::{AssetBase, loader},
};
use nsh_platform_tui::{AppOptions, AppView, NativeComponent};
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

    fn mount(&mut self, slot_id: u64, surface_id: String, view: AppView) {
        self.unmount(slot_id);

        self.surfaces.push(MountedSurface {
            id: slot_id,
            surface_id,
            view: Rc::new(RefCell::new(view)),
            area: Rect::default(),
        });
    }

    fn unmount(&mut self, slot_id: u64) {
        if let Some(pos) = self.surfaces.iter().position(|entry| entry.id == slot_id) {
            let removed = self.surfaces.remove(pos);
            removed.view.borrow_mut().stop();
        }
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

    fn stop_all(&mut self) {
        let drained: Vec<MountedSurface> = self.surfaces.drain(..).collect();

        for entry in drained {
            entry.view.borrow_mut().stop();
        }
    }
}

fn register_plugin_surface(
    view: &mut AppView,
    controller: &Arc<HostController>,
    registry: &Rc<RefCell<SurfaceRegistry>>,
) -> Result<(), TuiError> {
    let surface_controller = Arc::clone(controller);
    let surface_registry = Rc::clone(registry);

    view.register_component(
        PLUGIN_SURFACE_COMPONENT,
        Box::new(move || {
            Box::new(PluginSurface::new(
                Arc::clone(&surface_controller),
                Rc::clone(&surface_registry),
            ))
        }),
    )
    .map_err(|err| TuiError::Bundle(anyhow::anyhow!("{err}")))
}

struct AssetReader(AssetBase);

impl nsh_engine::Assets for AssetReader {
    fn read(&self, uri: &str) -> Result<Vec<u8>, String> {
        if !uri.starts_with("asset:/") {
            return Err(format!("not an asset URI: {uri}"));
        }

        let context = loader::Context {
            asset_base: Some(self.0.clone()),
            ..loader::Context::default()
        };

        match context.resolve(uri) {
            Some(location) => loader::read_now(&location, &context).map(|b| b.to_vec()),
            None => Err(format!("{uri}: no asset location configured")),
        }
    }

    fn base(&self) -> Option<AssetBase> {
        Some(self.0.clone())
    }
}

struct PluginSurface {
    slot_id: u64,
    controller: Arc<HostController>,
    registry: Rc<RefCell<SurfaceRegistry>>,
}

impl PluginSurface {
    fn new(controller: Arc<HostController>, registry: Rc<RefCell<SurfaceRegistry>>) -> Self {
        let slot_id = registry.borrow_mut().allocate_id();

        Self {
            slot_id,
            controller,
            registry,
        }
    }

    fn mount(&mut self, surface_id: &str) {
        if self.registry.borrow().surface_id_for(self.slot_id) == Some(surface_id) {
            return;
        }

        self.registry.borrow_mut().unmount(self.slot_id);

        let Some(prepared) = self.controller.surface(surface_id) else {
            return;
        };

        let mut options = AppOptions::default();
        options.appearance = prepared.appearance;
        options.ui_sets = tui_ui_sets();
        options.host = prepared.host_channel;
        options.assets = Some(Arc::new(AssetReader(AssetBase::Http(
            prepared.asset_base_url,
        ))));

        let mut view = AppView::new(options);

        if register_plugin_surface(&mut view, &self.controller, &self.registry).is_err() {
            return;
        }

        if view.load(prepared.bundle).is_ok() {
            self.registry
                .borrow_mut()
                .mount(self.slot_id, surface_id.to_owned(), view);
        }
    }

    fn unmount(&mut self) {
        self.registry.borrow_mut().unmount(self.slot_id);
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

/// Runs the Canopy terminal UI using the shared NSH shell bundle and [`HostController`].
pub async fn run_tui(controller: Arc<HostController>) -> Result<(), TuiError> {
    let registry = Rc::new(RefCell::new(SurfaceRegistry::default()));

    let mut shell_options = AppOptions::default();
    shell_options.appearance = controller.appearance();
    shell_options.ui_sets = tui_ui_sets();
    shell_options.host = controller.shell_channel();

    let mut shell_view = AppView::new(shell_options);

    register_plugin_surface(&mut shell_view, &controller, &registry)?;

    let bundle = controller.shell_bundle()?;
    shell_view.load(bundle)?;
    shell_view.set_focused(true);

    // `None` focuses the shell chrome (rail, top bar, login); `Some(slot_id)` focuses a plugin surface.
    let mut focused_slot: Option<u64> = None;

    enable_raw_mode()?;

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

    let loop_result = (async {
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
                && !registry.borrow().surfaces.iter().any(|entry| entry.id == slot)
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

                    if key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::ALT) {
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
    .await;

    registry.borrow_mut().stop_all();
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
                manifest_path: Some(repo_root.join("plugins/workspace/canopy-plugin.toml")),
                name: None,
                output: Some(ws_dir.clone()),
            })
            .await
            .unwrap();

        let todo_dir = temp.path().join("todo.plugin");

        builder
            .build(&BuildRequest {
                manifest_path: Some(repo_root.join("plugins/todo/canopy-plugin.toml")),
                name: None,
                output: Some(todo_dir.clone()),
            })
            .await
            .unwrap();

        let ws_source = std::fs::read_to_string(ws_dir.join("files/frontend.js")).unwrap();
        let caps = canopy_host_nsh::capabilities_json(
            canopy_host_nsh::DEFAULT_PLUGIN_CAPABILITIES,
        );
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
                    call.resolve(json!([{ "name": "canopy/todo", "version": "1.0.0", "label": "Todo List" }]));
                }
                "list_folders" => {
                    call.resolve(json!([]));
                }
                "list_workspaces" => {
                    call.resolve(json!([{
                        "name": "NSH Launch Checklist",
                        "plugin": {
                            "instance_id": "todo-1",
                            "name": "canopy/todo",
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

    #[test]
    fn asset_reader_reads_from_directory_and_exposes_base() {
        use nsh_engine::Assets as _;

        let dir = tempfile::tempdir().unwrap();
        let img_dir = dir.path().join("img");

        std::fs::create_dir_all(&img_dir).unwrap();
        std::fs::write(img_dir.join("logo.txt"), b"hello").unwrap();

        let base = AssetBase::Directory(dir.path().to_path_buf());
        let reader = AssetReader(base.clone());

        assert_eq!(reader.base(), Some(base));
        assert_eq!(reader.read("asset:/img/logo.txt").unwrap(), b"hello");
        assert!(reader.read("https://example.com/logo.txt").is_err());
    }
}
