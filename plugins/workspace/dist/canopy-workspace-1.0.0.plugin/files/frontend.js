import * as rt from "nsh:rt";
import { append, bindProp, component, element, insert, list, prop, setup, text } from "nsh:rt";
import { cleanup, context, effect, horizontalSizeClass, host, mount, nativeComponent, platform, resource, setColorScheme, setTheme, signal, untracked } from "nsh";
import { NavPage, NavStack, SplitView, createNavStack } from "nsh/base";
import { Alert, AlertDescription, Badge, Button, Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle, Field, FieldGroup, FieldLabel, Icon, Input, InputGroup, InputGroupAddon, Item, ItemActions, ItemContent, ItemDescription, ItemTitle, Separator, Spinner, Tabs, TabsClose, TabsList, TabsTrigger } from "nsh-longbridge";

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
/** Embeds another Canopy plugin instance anywhere inside an NSH layout tree. */
function PluginSurface(props) {
	const surfaceId = signal(null);
	const error = signal(null);
	effect(() => {
		const req = {
			instanceId: props.instanceId,
			name: props.name,
			version: props.version
		};
		let cancelled = false;
		let mountedId = null;
		surfaceId.set(null);
		error.set(null);
		host.call(HOST_CHANNELS.mountSurface, req).then((res) => {
			if (cancelled) {
				if (res?.surfaceId) host.call(HOST_CHANNELS.unmountSurface, { surfaceId: res.surfaceId }).catch(() => {});
				return;
			}
			mountedId = res.surfaceId;
			surfaceId.set(res.surfaceId);
		}).catch((err) => {
			if (!cancelled) error.set(err instanceof Error ? err.message : String(err));
		});
		return () => {
			cancelled = true;
			if (mountedId) {
				const id = mountedId;
				mountedId = null;
				host.call(HOST_CHANNELS.unmountSurface, { surfaceId: id }).catch(() => {});
			}
		};
	});
	return (() => {
		const __nsh_hv0 = element("view");
		bindProp(__nsh_hv0, "class", () => props.class ?? "flex-1");
		bindProp(__nsh_hv0, "style", () => props.style);
		insert(__nsh_hv0, [() => error() !== null && (() => {
			const __nsh_hv1 = element("view");
			prop(__nsh_hv1, "class", "flex-1 items-center justify-center p-4");
			const __nsh_hv2 = element("text");
			prop(__nsh_hv2, "class", "text-xs text-destructive");
			insert(__nsh_hv2, () => error());
			append(__nsh_hv1, __nsh_hv2);
			return __nsh_hv1;
		})(), () => surfaceId() !== null && component(NativePluginSurface, {
			get surfaceId() {
				return surfaceId();
			},
			class: "flex-1"
		})]);
		return __nsh_hv0;
	})();
}

//#endregion
//#region workspace.ts
function compareEntries(a, b) {
	if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
	if (a.created_at !== b.created_at) return a.created_at < b.created_at ? -1 : 1;
	return a.plugin.instance_id < b.plugin.instance_id ? -1 : a.plugin.instance_id > b.plugin.instance_id ? 1 : 0;
}
var WorkspaceList = class WorkspaceList {
	entries;
	activeId;
	constructor(entries, activeId = null) {
		this.entries = entries;
		this.activeId = activeId;
	}
	static fromEntries(items, previousActiveId = null, autoSelectFirst = false) {
		const entries = /* @__PURE__ */ new Map();
		for (const entry of items) entries.set(entry.plugin.instance_id, entry);
		let activeId = previousActiveId && entries.has(previousActiveId) ? previousActiveId : null;
		if (activeId === null && autoSelectFirst && entries.size > 0) activeId = Array.from(entries.values()).sort(compareEntries)[0]?.plugin.instance_id ?? null;
		return new WorkspaceList(entries, activeId);
	}
	isEmpty() {
		return this.entries.size === 0;
	}
	active() {
		return this.activeId ? this.entries.get(this.activeId) ?? null : null;
	}
	select(instanceId) {
		return new WorkspaceList(this.entries, instanceId);
	}
	upsert(entry) {
		const entries = new Map(this.entries);
		entries.set(entry.plugin.instance_id, entry);
		return new WorkspaceList(entries, this.activeId ?? entry.plugin.instance_id);
	}
	remove(instanceId) {
		if (!this.entries.has(instanceId) && this.activeId !== instanceId) return this;
		const entries = new Map(this.entries);
		entries.delete(instanceId);
		let activeId = this.activeId === instanceId ? null : this.activeId;
		if (activeId === null && entries.size > 0) activeId = Array.from(entries.values()).sort(compareEntries)[0]?.plugin.instance_id ?? null;
		return new WorkspaceList(entries, activeId);
	}
	applyEvent(event) {
		switch (event.name) {
			case "workspace.entry_created": return this.upsert(event.payload);
			case "workspace.entry_deleted": return this.remove(event.payload.plugin.instance_id);
		}
	}
	ordered() {
		return Array.from(this.entries.values()).sort(compareEntries);
	}
};
function formatError(err) {
	return err instanceof Error ? err.message : String(err);
}
function shortPluginTag(name) {
	const parts = name.split("/");
	return parts[parts.length - 1] ?? name;
}

//#endregion
//#region frontend.tsx
function iconForPlugin(name) {
	if (name.endsWith("/chat")) return "activity";
	if (name.endsWith("/todo")) return "circle-check";
	if (name.endsWith("/workspace")) return "layout-dashboard";
	return "folder";
}
function App() {
	const { rpc, linkState, onEvent, setRailHidden } = useCanopy();
	const selectedPluginIdx = signal(0);
	const filter = signal("");
	const createOpen = signal(false);
	const newName = signal("");
	const busy = signal(false);
	const error = signal(null);
	const visibility = signal("all");
	const sidebarNav = createNavStack(["list"]);
	const detailNav = createNavStack(["detail"]);
	const compact = () => horizontalSizeClass() === "compact";
	const isIos = platform.os === "ios";
	let hidRail = false;
	const layout = resource(() => linkState() === "connected" ? true : null, async () => await rpc.workspace_layout() ?? "sidebar", { initialValue: "sidebar" });
	const allowed = resource(() => linkState() === "connected" ? true : null, async () => await rpc.allowed_workspace_plugins() ?? [], { initialValue: [] });
	const workspace = resource(() => linkState() === "connected" ? layout() : null, async (currentLayout) => {
		const items = await rpc.list_workspaces();
		const previousActiveId = untracked(() => workspace())?.activeId ?? null;
		return WorkspaceList.fromEntries(items ?? [], previousActiveId, currentLayout === "tabs");
	});
	onEvent((event) => {
		const list = workspace();
		if (list) workspace.mutate(list.applyEvent(event));
	});
	const openEntry = (entry) => {
		const list = workspace();
		if (list) workspace.mutate(list.upsert(entry).select(entry.plugin.instance_id));
		error.set(null);
		if (compact() && layout() === "sidebar") visibility.set("detailOnly");
	};
	const selectById = (instanceId) => {
		const list = workspace();
		if (list) workspace.mutate(list.select(instanceId));
		error.set(null);
	};
	const openCreateDialog = () => {
		newName.set("");
		error.set(null);
		createOpen.set(true);
	};
	const createEntry = async () => {
		const title = newName().trim();
		const plugins = allowed();
		if (!title || busy() || linkState() !== "connected" || plugins.length === 0) return;
		const plugin = plugins[selectedPluginIdx() % plugins.length];
		busy.set(true);
		error.set(null);
		try {
			const created = await rpc.create(title, plugin.name, plugin.version, plugin.label);
			newName.set("");
			createOpen.set(false);
			openEntry(created);
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const deleteEntry = async (entry) => {
		if (entry.pinned || busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			await rpc.delete(entry.plugin.instance_id);
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const entries = () => workspace()?.ordered() ?? [];
	const activeId = () => workspace()?.activeId ?? null;
	const activeEntry = () => workspace()?.active() ?? null;
	const isDisconnected = () => linkState() !== "connected";
	const canCreate = () => !busy() && !isDisconnected() && allowed().length > 0;
	const isTabs = () => layout() === "tabs";
	effect(() => {
		if (layout() !== "sidebar") return;
		const shouldHide = !platform.desktop && compact() && visibility() === "detailOnly";
		if (shouldHide !== hidRail) {
			hidRail = shouldHide;
			setRailHidden(shouldHide);
		}
	});
	cleanup(() => {
		if (hidRail) {
			hidRail = false;
			setRailHidden(false);
		}
	});
	const filteredEntries = () => {
		const q = filter().trim().toLowerCase();
		if (!q) return entries();
		return entries().filter((entry) => entry.name.toLowerCase().includes(q) || entry.plugin.name.toLowerCase().includes(q));
	};
	const createNoun = () => isTabs() ? "tab" : "workspace";
	return (() => {
		const __nsh_hv0 = element("view");
		prop(__nsh_hv0, "class", "flex-1 bg-background");
		insert(__nsh_hv0, [() => isTabs() ? (() => {
			const __nsh_hv1 = element("view");
			prop(__nsh_hv1, "class", "flex-1 bg-background");
			const __nsh_hv2 = element("view");
			prop(__nsh_hv2, "class", "flex-row items-center gap-2 px-4 pt-2 pb-0.5 border-b border-border bg-card/60");
			insert(__nsh_hv2, [
				component(Tabs, {
					get value() {
						return activeId();
					},
					onChange: ({ value }) => selectById(value),
					class: "shrink min-w-0",
					get children() {
						return component(TabsList, {
							variant: "line",
							size: "md",
							class: "border-b-0 gap-1",
							get children() {
								return entries().map((entry) => component(TabsTrigger, {
									get value() {
										return entry.plugin.instance_id;
									},
									get icon() {
										return iconForPlugin(entry.plugin.name);
									},
									get textValue() {
										return entry.name;
									},
									class: "group px-3 py-2",
									get onClose() {
										return entry.pinned ? void 0 : () => void deleteEntry(entry);
									},
									get children() {
										return [() => entry.name, () => !entry.pinned && component(TabsClose, {
											class: "opacity-0 group-hover:opacity-100",
											get accessibilityLabel() {
												return `Close ${entry.name}`;
											}
										})];
									}
								}));
							}
						});
					}
				}),
				() => allowed().length > 0 && component(Button, {
					variant: "outline",
					size: "sm",
					icon: "plus",
					iconOnly: true,
					get disabled() {
						return !canCreate();
					},
					onPress: openCreateDialog,
					class: "mb-1",
					accessibilityLabel: "Add tab"
				}),
				() => isDisconnected() && (() => {
					const __nsh_hv3 = element("view");
					prop(__nsh_hv3, "class", "ml-auto mb-1");
					insert(__nsh_hv3, component(Badge, {
						variant: "outline",
						get children() {
							return "Disconnected";
						}
					}));
					return __nsh_hv3;
				})()
			]);
			append(__nsh_hv1, __nsh_hv2);
			insert(__nsh_hv1, [
				() => error() !== null && (() => {
					const __nsh_hv4 = element("view");
					prop(__nsh_hv4, "class", "px-4 pt-3");
					insert(__nsh_hv4, component(Alert, {
						variant: "destructive",
						icon: "octagon-x",
						get children() {
							return component(AlertDescription, { get children() {
								return error();
							} });
						}
					}));
					return __nsh_hv4;
				})(),
				() => workspace.error() !== void 0 && (() => {
					const __nsh_hv5 = element("view");
					prop(__nsh_hv5, "class", "px-4 pt-3");
					insert(__nsh_hv5, component(Alert, {
						variant: "destructive",
						icon: "octagon-x",
						get children() {
							return component(AlertDescription, { get children() {
								return ["Couldn’t load tabs: ", () => formatError(workspace.error())];
							} });
						}
					}));
					return __nsh_hv5;
				})(),
				() => !workspace() && (workspace.loading() || isDisconnected()) ? component(Empty, {
					class: "flex-1",
					get children() {
						return component(EmptyHeader, { get children() {
							return [component(EmptyMedia, {
								variant: "icon",
								get children() {
									return component(Spinner, {});
								}
							}), component(EmptyTitle, { get children() {
								return isDisconnected() ? "Waiting for connection..." : "Loading channel...";
							} })];
						} });
					}
				}) : activeEntry() ? component(PluginSurface, {
					get instanceId() {
						return activeEntry().plugin.instance_id;
					},
					get name() {
						return activeEntry().plugin.name;
					},
					get version() {
						return activeEntry().plugin.version;
					},
					class: "flex-1"
				}) : component(Empty, {
					class: "flex-1",
					get children() {
						return [component(EmptyHeader, { get children() {
							return [
								component(EmptyMedia, {
									variant: "icon",
									get children() {
										return component(Icon, { name: "layout-dashboard" });
									}
								}),
								component(EmptyTitle, { get children() {
									return "No tabs yet";
								} }),
								component(EmptyDescription, { get children() {
									return "Add a tab to mount a plugin inside this space.";
								} })
							];
						} }), () => allowed().length > 0 && component(EmptyContent, { get children() {
							return component(Button, {
								icon: "plus",
								get disabled() {
									return !canCreate();
								},
								onPress: openCreateDialog,
								get children() {
									return "Add tab";
								}
							});
						} })];
					}
				})
			]);
			return __nsh_hv1;
		})() : component(SplitView, {
			class: "flex-1 bg-background",
			get columnVisibility() {
				return visibility();
			},
			sidebarWidth: {
				min: 200,
				ideal: 288,
				max: 420
			},
			onColumnVisibilityChange: ({ columnVisibility }) => visibility.set(columnVisibility),
			get sidebar() {
				return component(NavStack, {
					state: sidebarNav,
					get children() {
						return () => component(NavPage, {
							title: "Workspaces",
							headerClass: "bg-card text-foreground tint-primary",
							get children() {
								return (() => {
									const __nsh_hv6 = element("view");
									prop(__nsh_hv6, "class", "flex-1 bg-card border-r border-border p-3 gap-3");
									insert(__nsh_hv6, [
										component(Item, {
											size: "xs",
											class: "px-1",
											get children() {
												return [component(ItemContent, { get children() {
													return component(ItemTitle, { get children() {
														return [
															"WORKSPACES",
															component(Badge, {
																variant: "secondary",
																get children() {
																	return String(entries().length);
																}
															}),
															() => isDisconnected() && component(Badge, {
																variant: "outline",
																get children() {
																	return "Disconnected";
																}
															})
														];
													} });
												} }), component(ItemActions, { get children() {
													return component(Button, {
														size: "xs",
														icon: "plus",
														iconOnly: true,
														get disabled() {
															return !canCreate();
														},
														onPress: openCreateDialog,
														accessibilityLabel: "Create workspace"
													});
												} })];
											}
										}),
										component(InputGroup, {
											size: "sm",
											get children() {
												return [component(InputGroupAddon, {
													align: "inlineStart",
													get children() {
														return component(Icon, { name: "search" });
													}
												}), component(Input, {
													get value() {
														return filter();
													},
													onChange: ({ value }) => filter.set(value),
													placeholder: "Filter spaces...",
													accessibilityLabel: "Filter workspaces"
												})];
											}
										}),
										() => error() !== null && component(Alert, {
											variant: "destructive",
											icon: "octagon-x",
											get children() {
												return component(AlertDescription, { get children() {
													return error();
												} });
											}
										}),
										() => workspace.error() !== void 0 && component(Alert, {
											variant: "destructive",
											icon: "octagon-x",
											get children() {
												return component(AlertDescription, { get children() {
													return ["Couldn’t load spaces: ", () => formatError(workspace.error())];
												} });
											}
										}),
										() => !workspace() && (workspace.loading() || isDisconnected()) && component(Item, {
											size: "sm",
											get children() {
												return [component(Spinner, { size: "xs" }), component(ItemDescription, { get children() {
													return isDisconnected() ? "Waiting for connection..." : "Loading spaces...";
												} })];
											}
										}),
										() => workspace() !== void 0 && workspace().isEmpty() && component(Empty, {
											class: "flex-none p-4 border",
											get children() {
												return [component(EmptyHeader, { get children() {
													return [component(EmptyTitle, { get children() {
														return "No spaces yet";
													} }), component(EmptyDescription, { get children() {
														return "Create your first workspace to begin.";
													} })];
												} }), component(EmptyContent, { get children() {
													return component(Button, {
														size: "sm",
														icon: "plus",
														get disabled() {
															return !canCreate();
														},
														onPress: openCreateDialog,
														get children() {
															return "New workspace";
														}
													});
												} })];
											}
										}),
										() => workspace() !== void 0 && !workspace().isEmpty() && filteredEntries().length === 0 && component(Item, {
											size: "sm",
											get children() {
												return component(ItemDescription, { get children() {
													return "No matching spaces.";
												} });
											}
										}),
										component(list, {
											get each() {
												return filteredEntries();
											},
											keyExtractor: (entry) => entry.plugin.instance_id,
											estimatedItemSize: 44,
											class: "flex-1",
											get children() {
												return (entry) => component(Item, {
													size: "xs",
													class: "px-0 py-0.5",
													get children() {
														return [component(ItemContent, { get children() {
															return component(Button, {
																get variant() {
																	return activeId() === entry().plugin.instance_id ? "secondary" : "ghost";
																},
																size: "sm",
																get selected() {
																	return activeId() === entry().plugin.instance_id;
																},
																onPress: () => openEntry(entry()),
																class: "justify-between",
																get children() {
																	return [(() => {
																		const __nsh_hv7 = element("text");
																		prop(__nsh_hv7, "class", "text-sm font-medium text-foreground");
																		const __nsh_hv8 = text("# ");
																		append(__nsh_hv7, __nsh_hv8);
																		insert(__nsh_hv7, () => entry().name);
																		return __nsh_hv7;
																	})(), component(Badge, {
																		variant: "outline",
																		get children() {
																			return shortPluginTag(entry().plugin.name);
																		}
																	})];
																}
															});
														} }), () => !entry().pinned && component(ItemActions, { get children() {
															return component(Button, {
																variant: "ghost",
																size: "xs",
																icon: "x",
																iconOnly: true,
																get disabled() {
																	return busy() || isDisconnected();
																},
																onPress: () => void deleteEntry(entry()),
																get accessibilityLabel() {
																	return `Delete ${entry().name}`;
																}
															});
														} })];
													}
												});
											}
										}),
										component(Separator, {}),
										component(Button, {
											variant: "outline",
											size: "sm",
											icon: "plus",
											get disabled() {
												return !canCreate();
											},
											onPress: openCreateDialog,
											get children() {
												return "Create workspace";
											}
										})
									]);
									return __nsh_hv6;
								})();
							}
						});
					}
				});
			},
			get detail() {
				return component(NavStack, {
					state: detailNav,
					get children() {
						return () => component(NavPage, {
							get title() {
								return activeEntry()?.name ?? "Workspace";
							},
							headerClass: "bg-card text-foreground tint-primary",
							get children() {
								return (() => {
									const __nsh_hv9 = element("view");
									prop(__nsh_hv9, "class", "flex-1 bg-background");
									insert(__nsh_hv9, [() => !isIos && compact() && component(Item, {
										size: "xs",
										class: "border-b border-border bg-card",
										get children() {
											return [component(Button, {
												variant: "ghost",
												size: "xs",
												icon: "chevron-left",
												onPress: () => visibility.set("all"),
												get children() {
													return "Workspaces";
												}
											}), () => activeEntry() && component(ItemTitle, { get children() {
												return activeEntry().name;
											} })];
										}
									}), () => activeEntry() ? component(PluginSurface, {
										get instanceId() {
											return activeEntry().plugin.instance_id;
										},
										get name() {
											return activeEntry().plugin.name;
										},
										get version() {
											return activeEntry().plugin.version;
										},
										class: "flex-1"
									}) : component(Empty, { get children() {
										return [component(EmptyHeader, { get children() {
											return [
												component(EmptyMedia, {
													variant: "icon",
													get children() {
														return component(Icon, { name: "layout-dashboard" });
													}
												}),
												component(EmptyTitle, { get children() {
													return "No workspace selected";
												} }),
												component(EmptyDescription, { get children() {
													return "Choose a space from the sidebar or create a new one to get started.";
												} })
											];
										} }), component(EmptyContent, { get children() {
											return component(Button, {
												icon: "plus",
												get disabled() {
													return !canCreate();
												},
												onPress: openCreateDialog,
												get children() {
													return "Create workspace";
												}
											});
										} })];
									} })]);
									return __nsh_hv9;
								})();
							}
						});
					}
				});
			}
		}), component(Dialog, {
			get open() {
				return createOpen();
			},
			onOpenChange: ({ open }) => createOpen.set(open),
			get children() {
				return component(DialogContent, { get children() {
					return [
						component(DialogHeader, { get children() {
							return [component(DialogTitle, { get children() {
								return isTabs() ? "Add tab" : "Create workspace";
							} }), component(DialogDescription, { get children() {
								return isTabs() ? "Mount a new plugin tab in this channel." : "Mount a new isolated plugin space in your sidebar.";
							} })];
						} }),
						component(FieldGroup, { get children() {
							return [
								component(Field, { get children() {
									return [component(FieldLabel, { get children() {
										return isTabs() ? "Tab name" : "Workspace name";
									} }), component(Input, {
										get value() {
											return newName();
										},
										get disabled() {
											return busy() || isDisconnected();
										},
										onChange: ({ value }) => newName.set(value),
										onSubmit: () => void createEntry(),
										get placeholder() {
											return isTabs() ? "e.g. Sprint Tasks" : "e.g. engineering";
										},
										get accessibilityLabel() {
											return isTabs() ? "Tab name" : "Workspace name";
										}
									})];
								} }),
								component(Field, { get children() {
									return [component(FieldLabel, { get children() {
										return "Plugin template";
									} }), () => allowed().map((plugin, idx) => {
										const isSelected = selectedPluginIdx() % Math.max(allowed().length, 1) === idx;
										return component(Button, {
											variant: isSelected ? "secondary" : "outline",
											selected: isSelected,
											onPress: () => selectedPluginIdx.set(idx),
											class: "h-auto py-2.5 px-3.5 justify-between",
											get children() {
												return [component(Item, {
													size: "xs",
													class: "p-0",
													get children() {
														return component(ItemContent, { get children() {
															return [component(ItemTitle, { get children() {
																return plugin.label ?? plugin.name;
															} }), component(ItemDescription, { get children() {
																return plugin.name;
															} })];
														} });
													}
												}), component(Badge, {
													variant: "outline",
													get children() {
														return ["v", () => plugin.version];
													}
												})];
											}
										});
									})];
								} }),
								() => error() !== null && component(Alert, {
									variant: "destructive",
									icon: "octagon-x",
									get children() {
										return component(AlertDescription, { get children() {
											return error();
										} });
									}
								})
							];
						} }),
						component(DialogFooter, { get children() {
							return [component(DialogClose, { get children() {
								return "Cancel";
							} }), component(Button, {
								get loading() {
									return busy();
								},
								get disabled() {
									return !newName().trim() || !canCreate();
								},
								onPress: () => void createEntry(),
								get children() {
									return busy() ? "Creating..." : isTabs() ? "Add tab" : `Create ${createNoun()}`;
								}
							})];
						} })
					];
				} });
			}
		})]);
		return __nsh_hv0;
	})();
}
mount(() => component(CanopyProvider, { get children() {
	return component(App, {});
} }));

//#endregion