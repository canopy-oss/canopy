import * as rt from "nsh:rt";
import { append, bindProp, clone, component, element, insert, list, prop, setup, template, text } from "nsh:rt";
import { cleanup, computed, context, effect, horizontalSizeClass, host, mount, nativeComponent, resource, setColorScheme, setTheme, signal } from "nsh";
import { Alert, AlertDescription, Avatar, AvatarBadge, Badge, Button, Checkbox, DescriptionDetails, DescriptionItem, DescriptionList, DescriptionTerm, Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle, Icon, Input, InputGroup, InputGroupAddon, Progress, ResizablePanel, ResizablePanelGroup, Separator, Skeleton, Spinner, Tabs, TabsList, TabsTrigger, Textarea } from "nsh-longbridge";

//#region \0nsh-app
(0, rt.target)?.("0.10.0");
setup(null, null, null, null, "{\"id\":null,\"name\":null,\"version\":null,\"build\":null,\"development\":false}");

//#endregion
//#region ../../../canopy-plugin/ts/generated.ts
const HOST_CHANNELS = {
	rpc: "canopy.rpc",
	mountSurface: "canopy.mountSurface",
	unmountSurface: "canopy.unmountSurface",
	getUsers: "canopy.users.get",
	listUsers: "canopy.users.list",
	setRailHidden: "canopy.setRailHidden",
	theme: "canopy.theme",
	event: "canopy.event",
	linkState: "canopy.linkState"
};
const PLUGIN_SURFACE_COMPONENT = "canopy.plugin-surface";

//#endregion
//#region ../../../canopy-plugin/ts/provider.tsx
const CanopyContext = context(null);
function applyHostTheme(theme) {
	if (!theme || typeof theme !== "object") return;
	const candidate = theme;
	if (!candidate.cssVars) return;
	setTheme(candidate);
	if (candidate.appearance === "light" || candidate.appearance === "dark" || candidate.appearance === "system") setColorScheme(candidate.appearance);
}
function initialLinkState(params) {
	return params.linkState === "connected" ? "connected" : "disconnected";
}
function createRpcProxy(call) {
	return new Proxy({}, { get(_target, prop) {
		if (typeof prop !== "string" || prop === "then") return;
		return (...args) => call(prop, args);
	} });
}
/** Provides Canopy host RPC, link state, theme synchronization, user directory, and live events to child components. */
function CanopyProvider(props) {
	const params = host.params ?? {};
	const linkState = signal(initialLinkState(params));
	const theme = signal(params.theme ?? null);
	const currentUser = signal(params.currentUser ?? null);
	const rawTenant = params.tenant;
	const tenant = signal(rawTenant && typeof rawTenant === "object" && typeof rawTenant.slug === "string" && typeof rawTenant.name === "string" ? {
		slug: rawTenant.slug,
		name: rawTenant.name
	} : null);
	const listeners = /* @__PURE__ */ new Set();
	const getUsers = async (ids) => {
		const unique = Array.from(new Set(ids.filter((id) => id.length > 0)));
		if (unique.length === 0) return {};
		const response = await host.call(HOST_CHANNELS.getUsers, { ids: unique });
		const map = {};
		if (response?.users) for (const user of response.users) map[user.id] = user;
		return map;
	};
	const listUsers = async (query) => {
		return await host.call(HOST_CHANNELS.listUsers, query ?? {});
	};
	const setRailHidden = async (hidden) => {
		try {
			await host.call(HOST_CHANNELS.setRailHidden, { hidden });
		} catch {}
	};
	if (params.theme) applyHostTheme(params.theme);
	const unsubTheme = host.on(HOST_CHANNELS.theme, (incoming) => {
		if (incoming && typeof incoming === "object") {
			theme.set(incoming);
			applyHostTheme(incoming);
		}
	});
	const unsubLink = host.on(HOST_CHANNELS.linkState, (incoming) => {
		const parsed = incoming;
		if (parsed?.state === "connected" || parsed?.state === "disconnected") linkState.set(parsed.state);
	});
	const unsubEvents = host.on(HOST_CHANNELS.event, (incoming) => {
		const event = incoming ?? {
			name: "",
			payload: null
		};
		for (const listener of listeners) listener(event);
	});
	cleanup(() => {
		unsubTheme();
		unsubLink();
		unsubEvents();
		listeners.clear();
	});
	const value = {
		linkState,
		theme,
		currentUser,
		tenant,
		call: (fn, args) => host.call(HOST_CHANNELS.rpc, {
			function: fn,
			data: args
		}),
		subscribe: (handler) => {
			listeners.add(handler);
			return () => {
				listeners.delete(handler);
			};
		},
		getUsers,
		listUsers,
		setRailHidden
	};
	return component(CanopyContext.Provider, {
		value,
		get children() {
			return props.children;
		}
	});
}
/** Returns typed RPC, link state, theme, user directory, and auto-cleaned event helpers from `<CanopyProvider>`. */
function useCanopy() {
	const ctx = CanopyContext();
	if (!ctx) throw new Error("useCanopy() must be called inside <CanopyProvider>");
	const rpc = createRpcProxy(ctx.call);
	const onEvent = (handler) => {
		const unsubscribe = typeof handler === "function" ? ctx.subscribe((event) => handler(event)) : ctx.subscribe((event) => {
			const fn = handler[event.name];
			fn?.(event.payload);
		});
		cleanup(unsubscribe);
		return unsubscribe;
	};
	const useUser = (idOrAccessor) => {
		const resolved = signal(null);
		effect(() => {
			const id = typeof idOrAccessor === "function" ? idOrAccessor() : idOrAccessor;
			if (!id) {
				resolved.set(null);
				return;
			}
			let active = true;
			cleanup(() => {
				active = false;
			});
			ctx.getUsers([id]).then((users) => {
				if (active) resolved.set(users[id] ?? null);
			}).catch(() => {});
		});
		return resolved;
	};
	const useUsers = (idsOrAccessor) => {
		const resolved = signal({});
		effect(() => {
			const ids = typeof idsOrAccessor === "function" ? idsOrAccessor() : idsOrAccessor;
			if (ids.length === 0) {
				resolved.set({});
				return;
			}
			let active = true;
			cleanup(() => {
				active = false;
			});
			ctx.getUsers(ids).then((users) => {
				if (active) resolved.set(users);
			}).catch(() => {});
		});
		return resolved;
	};
	return {
		rpc,
		linkState: ctx.linkState,
		theme: ctx.theme,
		currentUser: ctx.currentUser,
		tenant: ctx.tenant,
		onEvent,
		getUsers: ctx.getUsers,
		listUsers: ctx.listUsers,
		useUser,
		useUsers,
		setRailHidden: ctx.setRailHidden
	};
}

//#endregion
//#region ../../../canopy-plugin/ts/surface.tsx
const NativePluginSurface = nativeComponent(PLUGIN_SURFACE_COMPONENT, { props: ["surfaceId"] });

//#endregion
//#region todo.ts
var TodoList = class TodoList {
	items;
	selectedId;
	constructor(items, selectedId = null) {
		this.items = items;
		this.selectedId = selectedId;
	}
	static fromItems(items) {
		const map = /* @__PURE__ */ new Map();
		for (const todo of items) map.set(todo.id, todo);
		return new TodoList(map);
	}
	isEmpty() {
		return this.items.size === 0;
	}
	selected() {
		return this.selectedId ? this.items.get(this.selectedId) ?? null : null;
	}
	select(todo) {
		if (!todo) return new TodoList(this.items, null);
		const updated = this.upsert(todo);
		return new TodoList(updated.items, todo.id);
	}
	upsert(todo) {
		const existing = this.items.get(todo.id);
		if (existing && todo.revision < existing.revision) return this;
		const items = new Map(this.items);
		items.set(todo.id, todo);
		return new TodoList(items, this.selectedId);
	}
	remove(id) {
		if (!this.items.has(id) && this.selectedId !== id) return this;
		const items = new Map(this.items);
		items.delete(id);
		const selectedId = this.selectedId === id ? null : this.selectedId;
		return new TodoList(items, selectedId);
	}
	applyEvent(event) {
		switch (event.name) {
			case "todo.created":
			case "todo.updated": return this.upsert(event.payload);
			case "todo.deleted": return this.remove(event.payload.id);
		}
	}
	ordered() {
		const list = Array.from(this.items.values());
		list.sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
		return list;
	}
};
function formatError(err) {
	return err instanceof Error ? err.message : String(err);
}
function isNotFoundError(err) {
	return formatError(err).toLowerCase().includes("not found");
}

//#endregion
//#region frontend.tsx
const __nsh_ht0 = template([
	"text",
	{ class: "text-sm font-semibold text-foreground" },
	"Task details"
]);
const __nsh_ht1 = template([
	"text",
	{ class: "text-xs font-semibold uppercase tracking-wider text-muted-foreground" },
	"Assignee"
]);
const __nsh_ht2 = template([
	"text",
	{ class: "text-xs text-muted-foreground" },
	"Loading roster..."
]);
const __nsh_ht3 = template([
	"text",
	{ class: "text-xs text-muted-foreground px-2.5 py-2" },
	"No matching users"
]);
function formatShortDate(iso) {
	if (!iso) return "—";
	const d = new Date(iso);
	if (Number.isNaN(d.getTime())) return iso;
	return d.toLocaleString(void 0, {
		month: "short",
		day: "numeric",
		hour: "numeric",
		minute: "2-digit"
	});
}
function TodoSkeleton() {
	return (() => {
		const __nsh_hv0 = element("view");
		prop(__nsh_hv0, "class", "gap-2 px-5 py-3");
		insert(__nsh_hv0, () => [
			0,
			1,
			2,
			3
		].map((i) => (() => {
			const __nsh_hv1 = element("view");
			prop(__nsh_hv1, "class", "flex-row items-center gap-3 px-3.5 py-3 rounded-xl");
			insert(__nsh_hv1, [component(Skeleton, { class: "size-4 rounded" }), component(Skeleton, { class: `h-3.5 rounded ${i % 2 === 0 ? "w-3/5" : "w-2/5"}` })]);
			return __nsh_hv1;
		})()));
		return __nsh_hv0;
	})();
}
function App() {
	const { rpc, linkState, onEvent, listUsers, useUsers } = useCanopy();
	const title = signal("");
	const description = signal("");
	const filterMode = signal("all");
	const assigneeSearch = signal("");
	const inspectorWidth = signal(340);
	const busy = signal(false);
	const error = signal(null);
	const compact = () => horizontalSizeClass() === "compact";
	const tasks = resource(() => linkState() === "connected" ? true : null, async () => TodoList.fromItems(await rpc.list()));
	const assignees = resource(() => linkState() === "connected" && tasks()?.selected() ? assigneeSearch() : null, async (query) => {
		const trimmed = query.trim();
		return (await listUsers(trimmed ? {
			query: trimmed,
			limit: 20
		} : { limit: 20 })).users;
	});
	onEvent((event) => {
		const list = tasks();
		if (list) tasks.mutate(list.applyEvent(event));
	});
	const addTask = async () => {
		const trimmed = title().trim();
		const trimmedDesc = description().trim();
		if (!trimmed || busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			const created = await rpc.create(trimmed, trimmedDesc.length > 0 ? trimmedDesc : void 0);
			const list = tasks();
			if (list) tasks.mutate(list.upsert(created));
			title.set("");
			description.set("");
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const toggleTask = async (todo) => {
		if (busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			const updated = await rpc.complete(todo.id, !todo.completed);
			const list = tasks();
			if (list) tasks.mutate(list.upsert(updated));
		} catch (err) {
			if (isNotFoundError(err)) {
				const list = tasks();
				if (list) tasks.mutate(list.remove(todo.id));
			}
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const selectTask = async (todo) => {
		if (linkState() !== "connected") return;
		error.set(null);
		const list = tasks();
		if (list) tasks.mutate(list.select(todo));
		try {
			const fetched = await rpc.get(todo.id);
			const latest = tasks();
			if (latest && latest.selected()?.id === todo.id) tasks.mutate(latest.select(fetched));
		} catch (err) {
			error.set(formatError(err));
		}
	};
	const closeInspector = () => {
		const list = tasks();
		if (list) tasks.mutate(list.select(null));
	};
	const deleteTask = async (todo) => {
		if (busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			await rpc.delete(todo.id);
			const list = tasks();
			if (list) tasks.mutate(list.remove(todo.id));
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const assignTask = async (todo, assigneeId) => {
		if (busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			const updated = await rpc.assign(todo.id, assigneeId);
			const list = tasks();
			if (list) tasks.mutate(list.select(updated));
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const items = () => tasks()?.ordered() ?? [];
	const selected = () => tasks()?.selected() ?? null;
	const completedCount = () => items().filter((item) => item.completed).length;
	const activeCount = () => items().length - completedCount();
	const progressPct = () => items().length === 0 ? 0 : Math.round(completedCount() / items().length * 100);
	const isDisconnected = () => linkState() !== "connected";
	const hasSelection = computed(() => selected() !== null);
	const visibleItems = () => {
		const mode = filterMode();
		if (mode === "active") return items().filter((item) => !item.completed);
		if (mode === "completed") return items().filter((item) => item.completed);
		return items();
	};
	const referencedUserIds = () => {
		const ids = /* @__PURE__ */ new Set();
		for (const item of items()) {
			if (item.created_by) ids.add(item.created_by);
			if (item.assignee_id) ids.add(item.assignee_id);
		}
		return Array.from(ids);
	};
	const users = useUsers(referencedUserIds);
	const userProfile = (id) => id ? users()[id] ?? null : null;
	const userName = (id) => {
		if (!id) return null;
		return users()[id]?.displayName ?? id;
	};
	const mainPane = (() => {
		const __nsh_hv2 = element("view");
		prop(__nsh_hv2, "class", "flex-1 min-w-0 bg-card");
		const __nsh_hv3 = element("view");
		prop(__nsh_hv3, "class", "px-5 pt-4 pb-3 gap-3 border-b border-border/60");
		const __nsh_hv4 = element("view");
		prop(__nsh_hv4, "class", "flex-row items-center justify-between gap-3 flex-wrap");
		const __nsh_hv14 = element("view");
		prop(__nsh_hv14, "class", "flex-row items-center gap-2.5");
		insert(__nsh_hv14, [() => isDisconnected() && component(Badge, {
			variant: "outline",
			get children() {
				return "Offline";
			}
		}), () => items().length > 0 && (() => {
			const __nsh_hv15 = element("view");
			prop(__nsh_hv15, "class", "flex-row items-center gap-2");
			const __nsh_hv16 = element("view");
			prop(__nsh_hv16, "class", "w-24");
			insert(__nsh_hv16, component(Progress, { get value() {
				return progressPct();
			} }));
			const __nsh_hv17 = element("text");
			prop(__nsh_hv17, "class", "text-xs font-mono text-muted-foreground tabular-nums");
			const __nsh_hv18 = text("/");
			append(__nsh_hv17, __nsh_hv18);
			insert(__nsh_hv17, () => completedCount(), __nsh_hv18);
			insert(__nsh_hv17, () => items().length);
			append(__nsh_hv15, __nsh_hv16);
			append(__nsh_hv15, __nsh_hv17);
			return __nsh_hv15;
		})()]);
		append(__nsh_hv4, __nsh_hv14);
		insert(__nsh_hv4, component(Tabs, {
			get value() {
				return filterMode();
			},
			onChange: ({ value }) => filterMode.set(value),
			get children() {
				return component(TabsList, {
					size: "xs",
					accessibilityLabel: "Filter tasks",
					get children() {
						return [
							component(TabsTrigger, {
								value: "all",
								get children() {
									return (() => {
										const __nsh_hv5 = element("text");
										prop(__nsh_hv5, "class", "text-xs font-medium");
										const __nsh_hv6 = text("All (");
										const __nsh_hv7 = text(")");
										append(__nsh_hv5, __nsh_hv6);
										append(__nsh_hv5, __nsh_hv7);
										insert(__nsh_hv5, () => items().length, __nsh_hv7);
										return __nsh_hv5;
									})();
								}
							}),
							component(TabsTrigger, {
								value: "active",
								get children() {
									return (() => {
										const __nsh_hv8 = element("text");
										prop(__nsh_hv8, "class", "text-xs font-medium");
										const __nsh_hv9 = text("Active (");
										const __nsh_hv10 = text(")");
										append(__nsh_hv8, __nsh_hv9);
										append(__nsh_hv8, __nsh_hv10);
										insert(__nsh_hv8, () => activeCount(), __nsh_hv10);
										return __nsh_hv8;
									})();
								}
							}),
							component(TabsTrigger, {
								value: "completed",
								get children() {
									return (() => {
										const __nsh_hv11 = element("text");
										prop(__nsh_hv11, "class", "text-xs font-medium");
										const __nsh_hv12 = text("Done (");
										const __nsh_hv13 = text(")");
										append(__nsh_hv11, __nsh_hv12);
										append(__nsh_hv11, __nsh_hv13);
										insert(__nsh_hv11, () => completedCount(), __nsh_hv13);
										return __nsh_hv11;
									})();
								}
							})
						];
					}
				});
			}
		}), __nsh_hv14);
		const __nsh_hv19 = element("view");
		prop(__nsh_hv19, "class", "rounded-xl border border-border bg-muted/75 px-3.5 py-2 gap-2");
		const __nsh_hv20 = element("view");
		prop(__nsh_hv20, "class", "flex-row items-center gap-2");
		insert(__nsh_hv20, [
			component(Icon, {
				name: "plus",
				size: "sm",
				class: "text-foreground/70"
			}),
			component(Input, {
				get value() {
					return title();
				},
				variant: "unstyled",
				size: "sm",
				get disabled() {
					return busy() || isDisconnected();
				},
				onChange: ({ value }) => title.set(value),
				onSubmit: () => void addTask(),
				placeholder: "Add a task...",
				accessibilityLabel: "New task title",
				class: "flex-1 text-sm"
			}),
			() => title().trim().length > 0 && component(Button, {
				size: "xs",
				get loading() {
					return busy();
				},
				get disabled() {
					return busy() || isDisconnected();
				},
				onPress: () => void addTask(),
				get children() {
					return "Add";
				}
			})
		]);
		const __nsh_hv21 = element("view");
		prop(__nsh_hv21, "class", "pl-6 pb-0.5 border-t border-border/50 pt-2");
		insert(__nsh_hv21, component(Textarea, {
			get value() {
				return description();
			},
			variant: "unstyled",
			size: "sm",
			get disabled() {
				return busy() || isDisconnected();
			},
			onChange: ({ value }) => description.set(value),
			placeholder: "Add details or acceptance criteria...",
			accessibilityLabel: "Task description",
			class: "max-h-32 text-sm text-muted-foreground"
		}));
		append(__nsh_hv19, __nsh_hv20);
		append(__nsh_hv19, __nsh_hv21);
		append(__nsh_hv3, __nsh_hv4);
		append(__nsh_hv3, __nsh_hv19);
		append(__nsh_hv2, __nsh_hv3);
		insert(__nsh_hv2, [
			() => error() !== null && (() => {
				const __nsh_hv22 = element("view");
				prop(__nsh_hv22, "class", "px-5 pt-3");
				insert(__nsh_hv22, component(Alert, {
					variant: "destructive",
					icon: "octagon-x",
					get children() {
						return component(AlertDescription, { get children() {
							return error();
						} });
					}
				}));
				return __nsh_hv22;
			})(),
			() => tasks.error() !== void 0 && (() => {
				const __nsh_hv23 = element("view");
				prop(__nsh_hv23, "class", "px-5 pt-3");
				insert(__nsh_hv23, component(Alert, {
					variant: "destructive",
					icon: "octagon-x",
					get children() {
						return component(AlertDescription, { get children() {
							return ["Couldn’t load tasks: ", () => formatError(tasks.error())];
						} });
					}
				}));
				return __nsh_hv23;
			})(),
			() => !tasks() && (tasks.loading() || isDisconnected()) ? component(TodoSkeleton, {}) : items().length === 0 ? component(Empty, {
				class: "flex-1",
				get children() {
					return component(EmptyHeader, { get children() {
						return [
							component(EmptyMedia, {
								variant: "icon",
								get children() {
									return component(Icon, { name: "circle-check" });
								}
							}),
							component(EmptyTitle, { get children() {
								return "All clear";
							} }),
							component(EmptyDescription, { get children() {
								return "Add your first task above to get started.";
							} })
						];
					} });
				}
			}) : visibleItems().length === 0 ? component(Empty, {
				class: "flex-1",
				get children() {
					return component(EmptyHeader, { get children() {
						return [
							component(EmptyMedia, {
								variant: "icon",
								get children() {
									return component(Icon, { name: "circle-check" });
								}
							}),
							component(EmptyTitle, { get children() {
								return [
									"No ",
									() => filterMode(),
									" tasks"
								];
							} }),
							component(EmptyDescription, { get children() {
								return "Switch filters to view other tasks.";
							} })
						];
					} });
				}
			}) : component(list, {
				get each() {
					return visibleItems();
				},
				keyExtractor: (item) => item.id,
				estimatedItemSize: 48,
				class: "flex-1",
				contentClass: "px-4 py-3 gap-0.5",
				get children() {
					return (todo) => {
						const isSelected = () => selected()?.id === todo().id;
						const assignee = () => userProfile(todo().assignee_id);
						return (() => {
							const __nsh_hv24 = element("view");
							prop(__nsh_hv24, "class", "py-0.5");
							const __nsh_hv25 = element("view");
							prop(__nsh_hv25, "role", "button");
							bindProp(__nsh_hv25, "accessibilityLabel", () => todo().title);
							bindProp(__nsh_hv25, "accessibilityState", () => ({ selected: isSelected() }));
							prop(__nsh_hv25, "onPress", () => void selectTask(todo()));
							bindProp(__nsh_hv25, "class", () => `group flex-row items-center gap-3 px-3.5 py-2.5 rounded-xl border transition-colors duration-150 ${isSelected() ? "bg-accent/80 border-border/90" : "border-transparent hover:bg-muted/45"}`);
							const __nsh_hv26 = element("text");
							bindProp(__nsh_hv26, "class", () => `flex-1 min-w-0 truncate text-sm ${todo().completed ? "line-through text-muted-foreground" : "text-foreground"}`);
							insert(__nsh_hv26, () => todo().title);
							append(__nsh_hv25, __nsh_hv26);
							insert(__nsh_hv25, component(Checkbox, {
								get checked() {
									return todo().completed;
								},
								get disabled() {
									return busy() || isDisconnected();
								},
								onChange: () => void toggleTask(todo()),
								get accessibilityLabel() {
									return `Mark ${todo().title} ${todo().completed ? "incomplete" : "complete"}`;
								}
							}), __nsh_hv26);
							insert(__nsh_hv25, [() => todo().assignee_id && (() => {
								const __nsh_hv27 = element("view");
								prop(__nsh_hv27, "class", "flex-row items-center gap-1.5 shrink-0");
								const __nsh_hv28 = element("text");
								prop(__nsh_hv28, "class", "text-xs text-muted-foreground hidden sm:flex");
								insert(__nsh_hv28, () => userName(todo().assignee_id));
								append(__nsh_hv27, __nsh_hv28);
								insert(__nsh_hv27, component(Avatar, {
									size: "xs",
									get name() {
										return userName(todo().assignee_id) ?? "?";
									},
									get fallbackClass() {
										return assignee()?.kind === "agent" ? "bg-primary/15 text-primary" : void 0;
									},
									get children() {
										return assignee()?.kind === "agent" && component(AvatarBadge, { class: "bg-primary" });
									}
								}), __nsh_hv28);
								return __nsh_hv27;
							})(), component(Button, {
								variant: "ghost",
								size: "xs",
								icon: "trash-2",
								iconOnly: true,
								get disabled() {
									return busy() || isDisconnected();
								},
								onPress: () => void deleteTask(todo()),
								tooltip: "Delete task",
								get accessibilityLabel() {
									return `Delete ${todo().title}`;
								},
								class: "size-7 opacity-0 group-hover:opacity-100 transition-opacity text-muted-foreground hover:text-destructive"
							})]);
							append(__nsh_hv24, __nsh_hv25);
							return __nsh_hv24;
						})();
					};
				}
			})
		]);
		return __nsh_hv2;
	})();
	const inspectorPane = () => {
		const task = selected();
		return (() => {
			const __nsh_hv29 = element("view");
			prop(__nsh_hv29, "class", "flex-1 bg-card");
			const __nsh_hv30 = element("view");
			prop(__nsh_hv30, "class", "h-11 flex-row items-center justify-between gap-2 px-4 border-b border-border");
			const __nsh_hv31 = element("view");
			prop(__nsh_hv31, "class", "flex-row items-center gap-2");
			const __nsh_hv32 = clone(__nsh_ht0);
			append(__nsh_hv31, __nsh_hv32);
			insert(__nsh_hv31, () => compact() && component(Button, {
				variant: "ghost",
				size: "xs",
				icon: "chevron-left",
				onPress: closeInspector,
				get children() {
					return "Tasks";
				}
			}), __nsh_hv32);
			append(__nsh_hv30, __nsh_hv31);
			insert(__nsh_hv30, component(Button, {
				variant: "ghost",
				size: "xs",
				icon: "x",
				iconOnly: true,
				onPress: closeInspector,
				tooltip: "Close details",
				accessibilityLabel: "Close task details"
			}));
			const __nsh_hv33 = element("scroll");
			prop(__nsh_hv33, "class", "flex-1");
			prop(__nsh_hv33, "contentClass", "p-5 gap-5");
			const __nsh_hv34 = element("view");
			prop(__nsh_hv34, "class", "gap-3");
			const __nsh_hv35 = element("view");
			prop(__nsh_hv35, "class", "flex-row items-start gap-3");
			const __nsh_hv36 = element("view");
			prop(__nsh_hv36, "class", "pt-0.5");
			insert(__nsh_hv36, component(Checkbox, {
				get checked() {
					return task.completed;
				},
				get disabled() {
					return busy() || isDisconnected();
				},
				onChange: () => void toggleTask(task),
				accessibilityLabel: "Toggle task completion"
			}));
			const __nsh_hv37 = element("text");
			bindProp(__nsh_hv37, "class", () => `flex-1 text-base font-semibold leading-snug ${task.completed ? "line-through text-muted-foreground" : "text-foreground"}`);
			insert(__nsh_hv37, () => task.title);
			append(__nsh_hv35, __nsh_hv36);
			append(__nsh_hv35, __nsh_hv37);
			const __nsh_hv38 = element("view");
			prop(__nsh_hv38, "class", "flex-row items-center gap-2");
			insert(__nsh_hv38, [component(Badge, {
				get variant() {
					return task.completed ? "secondary" : "outline";
				},
				get children() {
					return task.completed ? "Completed" : "Open";
				}
			}), component(Button, {
				variant: "ghost",
				size: "xs",
				icon: "trash-2",
				get disabled() {
					return busy() || isDisconnected();
				},
				onPress: () => void deleteTask(task),
				class: "ml-auto text-muted-foreground hover:text-destructive",
				get children() {
					return "Delete";
				}
			})]);
			append(__nsh_hv34, __nsh_hv35);
			append(__nsh_hv34, __nsh_hv38);
			insert(__nsh_hv34, () => task.description && (() => {
				const __nsh_hv39 = element("view");
				prop(__nsh_hv39, "class", "rounded-lg border border-border/60 bg-background/40 px-3 py-2.5");
				const __nsh_hv40 = element("text");
				prop(__nsh_hv40, "class", "text-sm leading-relaxed text-muted-foreground");
				insert(__nsh_hv40, () => task.description);
				append(__nsh_hv39, __nsh_hv40);
				return __nsh_hv39;
			})());
			const __nsh_hv41 = element("view");
			prop(__nsh_hv41, "class", "gap-2.5");
			const __nsh_hv42 = element("view");
			prop(__nsh_hv42, "class", "flex-row items-center justify-between");
			const __nsh_hv43 = clone(__nsh_ht1);
			append(__nsh_hv42, __nsh_hv43);
			insert(__nsh_hv42, () => task.assignee_id && component(Button, {
				variant: "ghost",
				size: "xs",
				get disabled() {
					return busy() || isDisconnected();
				},
				onPress: () => void assignTask(task, ""),
				get children() {
					return "Unassign";
				}
			}));
			const __nsh_hv44 = element("view");
			prop(__nsh_hv44, "class", "rounded-lg border border-border bg-background/40 p-1 gap-0.5 max-h-48");
			insert(__nsh_hv44, () => assignees.loading() && (assignees() ?? []).length === 0 ? (() => {
				const __nsh_hv45 = element("view");
				prop(__nsh_hv45, "class", "flex-row items-center gap-2 px-2.5 py-2");
				const __nsh_hv46 = clone(__nsh_ht2);
				append(__nsh_hv45, __nsh_hv46);
				insert(__nsh_hv45, component(Spinner, { size: "xs" }), __nsh_hv46);
				return __nsh_hv45;
			})() : (assignees() ?? []).length === 0 ? clone(__nsh_ht3) : (assignees() ?? []).map((user) => {
				const isAssigned = task.assignee_id === user.id;
				return (() => {
					const __nsh_hv47 = element("view");
					prop(__nsh_hv47, "role", "button");
					prop(__nsh_hv47, "onPress", () => void assignTask(task, isAssigned ? "" : user.id));
					prop(__nsh_hv47, "class", `flex-row items-center justify-between gap-2 px-2.5 py-1.5 rounded-md transition-colors ${isAssigned ? "bg-accent" : "hover:bg-accent/50"}`);
					const __nsh_hv48 = element("view");
					prop(__nsh_hv48, "class", "flex-row items-center gap-2 min-w-0");
					const __nsh_hv49 = element("text");
					prop(__nsh_hv49, "class", "text-sm text-foreground truncate");
					insert(__nsh_hv49, () => user.displayName);
					append(__nsh_hv48, __nsh_hv49);
					insert(__nsh_hv48, component(Avatar, {
						size: "xs",
						get name() {
							return user.displayName;
						},
						get fallbackClass() {
							return user.kind === "agent" ? "bg-primary/15 text-primary" : void 0;
						},
						get children() {
							return user.kind === "agent" && component(AvatarBadge, { class: "bg-primary" });
						}
					}), __nsh_hv49);
					insert(__nsh_hv48, () => user.kind === "agent" && component(Badge, {
						variant: "outline",
						get children() {
							return "Agent";
						}
					}));
					append(__nsh_hv47, __nsh_hv48);
					insert(__nsh_hv47, () => isAssigned && component(Icon, {
						name: "check",
						size: "sm",
						class: "text-primary"
					}));
					return __nsh_hv47;
				})();
			}));
			append(__nsh_hv41, __nsh_hv42);
			append(__nsh_hv41, __nsh_hv44);
			insert(__nsh_hv41, component(InputGroup, {
				size: "sm",
				get children() {
					return [component(InputGroupAddon, {
						align: "inlineStart",
						get children() {
							return component(Icon, { name: "search" });
						}
					}), component(Input, {
						get value() {
							return assigneeSearch();
						},
						get disabled() {
							return busy() || isDisconnected();
						},
						onChange: ({ value }) => assigneeSearch.set(value),
						placeholder: "Search people or agents...",
						accessibilityLabel: "Search users to assign"
					})];
				}
			}), __nsh_hv44);
			append(__nsh_hv33, __nsh_hv34);
			append(__nsh_hv33, __nsh_hv41);
			insert(__nsh_hv33, component(Separator, {}), __nsh_hv41);
			insert(__nsh_hv33, [component(Separator, {}), component(DescriptionList, {
				size: "sm",
				get children() {
					return [
						component(DescriptionItem, { get children() {
							return [component(DescriptionTerm, { get children() {
								return "Author";
							} }), component(DescriptionDetails, { get children() {
								return userName(task.created_by) ?? "—";
							} })];
						} }),
						component(DescriptionItem, { get children() {
							return [component(DescriptionTerm, { get children() {
								return "Created";
							} }), component(DescriptionDetails, { get children() {
								return formatShortDate(task.created_at);
							} })];
						} }),
						component(DescriptionItem, { get children() {
							return [component(DescriptionTerm, { get children() {
								return "Updated";
							} }), component(DescriptionDetails, { get children() {
								return formatShortDate(task.updated_at);
							} })];
						} }),
						component(DescriptionItem, { get children() {
							return [component(DescriptionTerm, { get children() {
								return "Revision";
							} }), component(DescriptionDetails, { get children() {
								return ["r", () => task.revision];
							} })];
						} })
					];
				}
			})]);
			append(__nsh_hv29, __nsh_hv30);
			append(__nsh_hv29, __nsh_hv33);
			return __nsh_hv29;
		})();
	};
	return (() => {
		const __nsh_hv50 = element("view");
		prop(__nsh_hv50, "class", "flex-1 bg-card");
		insert(__nsh_hv50, () => !hasSelection() ? mainPane : compact() ? inspectorPane() : component(ResizablePanelGroup, {
			axis: "horizontal",
			class: "flex-1",
			get children() {
				return [component(ResizablePanel, {
					minSize: 300,
					get children() {
						return mainPane;
					}
				}), component(ResizablePanel, {
					get preferredSize() {
						return inspectorWidth();
					},
					minSize: 280,
					maxSize: 480,
					fixed: true,
					onResize: ({ size }) => inspectorWidth.set(size),
					get children() {
						return inspectorPane();
					}
				})];
			}
		}));
		return __nsh_hv50;
	})();
}
mount(() => component(CanopyProvider, { get children() {
	return component(App, {});
} }));

//#endregion