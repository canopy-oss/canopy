import * as rt from "nsh:rt";
import { append, bindProp, clone, component, element, insert, list, prop, setup, template, text } from "nsh:rt";
import { cleanup, computed, context, effect, horizontalSizeClass, host, mount, nativeComponent, platform, resource, setColorScheme, setTheme, signal } from "nsh";
import { Alert, AlertDescription, Avatar, AvatarBadge, AvatarGroup, Badge, Button, ButtonGroup, ContextMenu, Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DropdownMenuItem, DropdownMenuSeparator, Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle, Field, FieldDescription, FieldGroup, FieldLabel, HoverCard, Icon, Input, Popover, ResizablePanel, ResizablePanelGroup, ScrollArea, Select, Separator, Shimmer, Skeleton, Spinner, Switch, Tabs, TabsClose, TabsList, TabsTrigger, Textarea } from "nsh-longbridge";
import { EmojiPicker, TextView } from "nsh/base";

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
//#region chat.ts
const GROUP_WINDOW_MS = 3e5;
var MessageStore = class MessageStore {
	items;
	nextCursor;
	constructor(items, nextCursor = null) {
		this.items = items;
		this.nextCursor = nextCursor;
	}
	static fromPage(page) {
		const items = /* @__PURE__ */ new Map();
		for (const msg of page.messages) items.set(msg.id, msg);
		return new MessageStore(items, page.next_cursor);
	}
	isEmpty() {
		return this.items.size === 0;
	}
	get(id) {
		return this.items.get(id) ?? null;
	}
	upsert(message) {
		const existing = this.items.get(message.id);
		if (existing && message.revision < existing.revision) return this;
		const next = new Map(this.items);
		next.set(message.id, message);
		return new MessageStore(next, this.nextCursor);
	}
	remove(id) {
		if (!this.items.has(id)) return this;
		const next = new Map(this.items);
		next.delete(id);
		return new MessageStore(next, this.nextCursor);
	}
	prependPage(page) {
		const next = new Map(this.items);
		for (const msg of page.messages) {
			const existing = next.get(msg.id);
			if (!existing || msg.revision >= existing.revision) next.set(msg.id, msg);
		}
		return new MessageStore(next, page.next_cursor);
	}
	ordered() {
		const list = Array.from(this.items.values());
		list.sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
		return list;
	}
};
var AgentStatusStore = class AgentStatusStore {
	statuses;
	constructor(statuses = /* @__PURE__ */ new Map()) {
		this.statuses = statuses;
	}
	static fromList(list) {
		const map = /* @__PURE__ */ new Map();
		for (const status of list) map.set(`${status.thread_id}:${status.agent_id}`, status);
		return new AgentStatusStore(map);
	}
	upsert(status) {
		const key = `${status.thread_id}:${status.agent_id}`;
		const existing = this.statuses.get(key);
		if (existing && status.revision < existing.revision) return this;
		const next = new Map(this.statuses);
		next.set(key, status);
		return new AgentStatusStore(next);
	}
	activeForThread(threadId) {
		const result = [];
		for (const status of this.statuses.values()) {
			if (status.thread_id !== threadId) continue;
			if (status.state === "done" && status.summary.length === 0) continue;
			result.push(status);
		}
		result.sort((a, b) => a.agent_id < b.agent_id ? -1 : a.agent_id > b.agent_id ? 1 : 0);
		return result;
	}
};
function dayKey(date) {
	return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}
function formatDateDivider(iso) {
	const date = new Date(iso);
	if (Number.isNaN(date.getTime())) return "";
	const now = /* @__PURE__ */ new Date();
	const todayKey = dayKey(now);
	const yesterday = new Date(now);
	yesterday.setDate(now.getDate() - 1);
	const targetKey = dayKey(date);
	if (targetKey === todayKey) return "Today";
	if (targetKey === dayKey(yesterday)) return "Yesterday";
	const sameYear = date.getFullYear() === now.getFullYear();
	return date.toLocaleDateString(void 0, {
		weekday: "short",
		month: "short",
		day: "numeric",
		...sameYear ? {} : { year: "numeric" }
	});
}
function formatTime(iso) {
	const date = new Date(iso);
	if (Number.isNaN(date.getTime())) return "";
	return date.toLocaleTimeString(void 0, {
		hour: "numeric",
		minute: "2-digit"
	});
}
function formatRelativeTime(iso) {
	const date = new Date(iso);
	if (Number.isNaN(date.getTime())) return "";
	const diffMs = Date.now() - date.getTime();
	if (diffMs < 6e4) return "just now";
	if (diffMs < 36e5) return `${Math.floor(diffMs / 6e4)}m ago`;
	if (diffMs < 864e5) return `${Math.floor(diffMs / 36e5)}h ago`;
	return formatDateDivider(iso);
}
function buildTimelineRows(messages) {
	const rows = [];
	let lastDay = null;
	let prevMessage = null;
	for (const message of messages) {
		const date = new Date(message.created_at);
		const currentDay = Number.isNaN(date.getTime()) ? "unknown" : dayKey(date);
		if (currentDay !== lastDay) {
			rows.push({
				kind: "date",
				key: `date:${currentDay}`,
				label: formatDateDivider(message.created_at)
			});
			lastDay = currentDay;
			prevMessage = null;
		}
		let grouped = false;
		if (prevMessage !== null && prevMessage.author_id === message.author_id) {
			const prevTime = new Date(prevMessage.created_at).getTime();
			const currTime = date.getTime();
			if (!(prevMessage.reply_count > 0 || prevMessage.subscribed_agent_ids.length > 0) && Number.isFinite(prevTime) && Number.isFinite(currTime) && currTime - prevTime <= GROUP_WINDOW_MS) grouped = true;
		}
		rows.push({
			kind: "message",
			key: `msg:${message.id}`,
			message,
			grouped
		});
		prevMessage = message;
	}
	return rows;
}
function findActiveMention(text, caret) {
	const boundedCaret = Math.max(0, Math.min(caret, text.length));
	const before = text.slice(0, boundedCaret);
	const match = /(^|\s)@([^\s@\n]{0,32})$/.exec(before);
	if (!match) return null;
	const leadingLen = match[1].length;
	return {
		start: match.index + leadingLen,
		end: boundedCaret,
		query: match[2]
	};
}
function formatMentionToken(user) {
	const trimmed = user.displayName.trim();
	if (/\s/.test(trimmed)) return `@[${trimmed}]`;
	return `@${trimmed}`;
}
function collectMentionIds(body, trackedMentions) {
	const ids = /* @__PURE__ */ new Set();
	for (const [token, userId] of trackedMentions.entries()) if (body.includes(token)) ids.add(userId);
	return Array.from(ids);
}
function formatError(err) {
	return err instanceof Error ? err.message : String(err);
}

//#endregion
//#region components/AddTabDialog.tsx
const __nsh_ht0$4 = template([
	"text",
	{ class: "text-sm font-medium text-foreground" },
	"Tab name"
]);
const __nsh_ht1$3 = template([
	"text",
	{ class: "text-sm font-medium text-foreground" },
	"Plugin type"
]);
function humanizeKey(key) {
	return key.replace(/[_-]+/g, " ").replace(/\b\w/g, (ch) => ch.toUpperCase());
}
function editableFieldsForPlugin(plugin) {
	const schema = plugin?.config_schema;
	if (!schema || schema.type !== "object" || !schema.properties) return [];
	const locked = plugin?.config ?? {};
	const requiredSet = new Set(schema.required ?? []);
	const fields = [];
	for (const [key, propSchema] of Object.entries(schema.properties)) {
		if (key in locked) continue;
		if (propSchema.type !== "string" && propSchema.type !== "number" && propSchema.type !== "integer" && propSchema.type !== "boolean") continue;
		fields.push({
			key,
			label: humanizeKey(key),
			schema: propSchema,
			required: requiredSet.has(key)
		});
	}
	return fields;
}
function AddTabDialog(props) {
	const step = signal(1);
	const name = signal("");
	const selectedPluginKey = signal("0");
	const configValues = signal({});
	effect(() => {
		if (props.open()) {
			step.set(1);
			name.set("");
			selectedPluginKey.set("0");
			configValues.set({});
		}
	});
	const selectedPlugin = () => {
		const plugins = props.allowed();
		if (plugins.length === 0) return null;
		const idx = Number.parseInt(selectedPluginKey(), 10);
		return plugins[Number.isFinite(idx) && idx >= 0 && idx < plugins.length ? idx : 0] ?? null;
	};
	const fields = () => editableFieldsForPlugin(selectedPlugin());
	const hasConfigStep = () => fields().length > 0;
	const setFieldValue = (key, value) => {
		configValues.set({
			...configValues(),
			[key]: value
		});
	};
	const buildUserConfig = () => {
		const out = {};
		const values = configValues();
		for (const f of fields()) {
			const raw = values[f.key];
			if (f.schema.type === "boolean") {
				if (typeof raw === "boolean") out[f.key] = raw;
				else if (f.required) out[f.key] = false;
				continue;
			}
			if (f.schema.type === "number" || f.schema.type === "integer") {
				const str = typeof raw === "string" ? raw.trim() : "";
				if (str.length === 0) {
					if (f.required) return {
						valid: false,
						config: {}
					};
					continue;
				}
				const parsed = f.schema.type === "integer" ? Number.parseInt(str, 10) : Number(str);
				if (!Number.isFinite(parsed)) return {
					valid: false,
					config: {}
				};
				out[f.key] = parsed;
				continue;
			}
			const str = typeof raw === "string" ? raw.trim() : "";
			if (str.length === 0) {
				if (f.required) return {
					valid: false,
					config: {}
				};
				continue;
			}
			out[f.key] = str;
		}
		return {
			valid: true,
			config: out
		};
	};
	const step1Valid = () => Boolean(name().trim()) && selectedPlugin() !== null && !props.busy() && !props.disabled();
	const canSubmit = () => step1Valid() && buildUserConfig().valid;
	const submit = async () => {
		const plugin = selectedPlugin();
		const { valid, config } = buildUserConfig();
		if (!plugin || !valid || !name().trim() || props.busy() || props.disabled()) return;
		await props.onAdd({
			name: name().trim(),
			plugin,
			userConfig: config
		});
	};
	const handlePrimaryAction = () => {
		if (step() === 1 && hasConfigStep()) {
			if (step1Valid()) step.set(2);
			return;
		}
		submit();
	};
	const pluginItems = () => props.allowed().map((plugin, idx) => ({
		value: String(idx),
		title: plugin.label ? `${plugin.label} (${plugin.name})` : `${plugin.name} v${plugin.version}`
	}));
	return component(Dialog, {
		get open() {
			return props.open();
		},
		onOpenChange: ({ open }) => props.onOpenChange(open),
		get children() {
			return component(DialogContent, {
				class: "max-w-lg w-full p-0 gap-0 overflow-hidden",
				get children() {
					return [
						component(DialogHeader, {
							class: "px-6 pt-5 pb-4 border-b border-border bg-card/40",
							get children() {
								return [(() => {
									const __nsh_hv0 = element("view");
									prop(__nsh_hv0, "class", "flex-row items-center justify-between gap-2");
									insert(__nsh_hv0, [component(DialogTitle, { get children() {
										return step() === 1 ? "Add tab" : `Configure ${selectedPlugin()?.label ?? selectedPlugin()?.name ?? "tab"}`;
									} }), () => hasConfigStep() && component(Badge, {
										variant: "outline",
										get children() {
											return [
												"Step ",
												() => step(),
												" of 2"
											];
										}
									})]);
									return __nsh_hv0;
								})(), () => step() === 2 && component(DialogDescription, { get children() {
									return "Fill in the configuration options for this tab.";
								} })];
							}
						}),
						component(ScrollArea, {
							class: "max-h-[60vh]",
							get children() {
								return step() === 1 ? (() => {
									const __nsh_hv1 = element("view");
									prop(__nsh_hv1, "class", "px-6 py-5 gap-5");
									const __nsh_hv2 = element("view");
									prop(__nsh_hv2, "class", "gap-4");
									const __nsh_hv3 = element("view");
									prop(__nsh_hv3, "class", "gap-1.5");
									const __nsh_hv4 = clone(__nsh_ht0$4);
									append(__nsh_hv3, __nsh_hv4);
									insert(__nsh_hv3, component(Input, {
										get value() {
											return name();
										},
										get disabled() {
											return props.busy() || props.disabled();
										},
										onChange: ({ value }) => name.set(value),
										onSubmit: handlePrimaryAction,
										placeholder: "e.g. Sprint Tasks",
										accessibilityLabel: "Tab name"
									}));
									const __nsh_hv5 = element("view");
									prop(__nsh_hv5, "class", "gap-1.5");
									const __nsh_hv6 = clone(__nsh_ht1$3);
									append(__nsh_hv5, __nsh_hv6);
									insert(__nsh_hv5, [component(Select, {
										get items() {
											return pluginItems();
										},
										get value() {
											return selectedPluginKey();
										},
										get disabled() {
											return props.busy() || props.disabled() || props.allowed().length === 0;
										},
										onChange: ({ value }) => {
											if (value !== null) {
												selectedPluginKey.set(value);
												configValues.set({});
											}
										},
										placeholder: "Select plugin type",
										accessibilityLabel: "Plugin type",
										class: "w-full"
									}), () => selectedPlugin()?.description && (() => {
										const __nsh_hv7 = element("text");
										prop(__nsh_hv7, "class", "text-xs text-muted-foreground");
										insert(__nsh_hv7, () => selectedPlugin().description);
										return __nsh_hv7;
									})()]);
									append(__nsh_hv2, __nsh_hv3);
									append(__nsh_hv2, __nsh_hv5);
									append(__nsh_hv1, __nsh_hv2);
									insert(__nsh_hv1, () => props.error() !== null && component(Alert, {
										variant: "destructive",
										icon: "octagon-x",
										get children() {
											return component(AlertDescription, { get children() {
												return props.error();
											} });
										}
									}));
									return __nsh_hv1;
								})() : (() => {
									const __nsh_hv8 = element("view");
									prop(__nsh_hv8, "class", "px-6 py-5 gap-5");
									insert(__nsh_hv8, [component(FieldGroup, { get children() {
										return fields().map((f) => {
											const val = configValues()[f.key];
											if (f.schema.type === "boolean") return (() => {
												const __nsh_hv9 = element("view");
												prop(__nsh_hv9, "class", "flex-row items-center justify-between gap-3 py-1");
												const __nsh_hv10 = element("view");
												prop(__nsh_hv10, "class", "flex-1 min-w-0 gap-0.5");
												const __nsh_hv11 = element("text");
												prop(__nsh_hv11, "class", "text-sm font-medium text-foreground");
												insert(__nsh_hv11, [() => f.label, () => f.required ? " *" : ""]);
												append(__nsh_hv10, __nsh_hv11);
												insert(__nsh_hv10, () => f.schema.description && (() => {
													const __nsh_hv12 = element("text");
													prop(__nsh_hv12, "class", "text-xs text-muted-foreground");
													insert(__nsh_hv12, () => f.schema.description);
													return __nsh_hv12;
												})());
												append(__nsh_hv9, __nsh_hv10);
												insert(__nsh_hv9, component(Switch, {
													get checked() {
														return Boolean(val);
													},
													get disabled() {
														return props.busy() || props.disabled();
													},
													onChange: ({ checked }) => setFieldValue(f.key, checked),
													get accessibilityLabel() {
														return f.label;
													}
												}));
												return __nsh_hv9;
											})();
											if (f.schema.type === "string" && f.schema.enum && f.schema.enum.length > 0) {
												const enumItems = f.schema.enum.map((opt) => ({
													value: String(opt),
													title: String(opt)
												}));
												return component(Field, { get children() {
													return [
														component(FieldLabel, { get children() {
															return [() => f.label, () => f.required ? " *" : ""];
														} }),
														component(Select, {
															items: enumItems,
															value: typeof val === "string" ? val : null,
															get disabled() {
																return props.busy() || props.disabled();
															},
															onChange: ({ value }) => setFieldValue(f.key, value ?? ""),
															get placeholder() {
																return `Select ${f.label.toLowerCase()}`;
															},
															get accessibilityLabel() {
																return f.label;
															}
														}),
														() => f.schema.description && component(FieldDescription, { get children() {
															return f.schema.description;
														} })
													];
												} });
											}
											return component(Field, { get children() {
												return [
													component(FieldLabel, { get children() {
														return [() => f.label, () => f.required ? " *" : ""];
													} }),
													component(Input, {
														value: typeof val === "string" ? val : "",
														get disabled() {
															return props.busy() || props.disabled();
														},
														onChange: ({ value }) => setFieldValue(f.key, value),
														get placeholder() {
															return f.schema.type === "integer" || f.schema.type === "number" ? "Enter a number" : `Enter ${f.label.toLowerCase()}`;
														},
														get accessibilityLabel() {
															return f.label;
														}
													}),
													() => f.schema.description && component(FieldDescription, { get children() {
														return f.schema.description;
													} })
												];
											} });
										});
									} }), () => props.error() !== null && component(Alert, {
										variant: "destructive",
										icon: "octagon-x",
										get children() {
											return component(AlertDescription, { get children() {
												return props.error();
											} });
										}
									})]);
									return __nsh_hv8;
								})();
							}
						}),
						component(DialogFooter, {
							class: "px-6 py-4 border-t border-border bg-card/40",
							get children() {
								return [() => step() === 2 ? component(Button, {
									variant: "outline",
									get disabled() {
										return props.busy();
									},
									onPress: () => step.set(1),
									get children() {
										return "Back";
									}
								}) : component(DialogClose, { get children() {
									return "Cancel";
								} }), () => step() === 1 && hasConfigStep() ? component(Button, {
									iconEnd: "arrow-right",
									get disabled() {
										return !step1Valid();
									},
									onPress: handlePrimaryAction,
									get children() {
										return "Next";
									}
								}) : component(Button, {
									get loading() {
										return props.busy();
									},
									get disabled() {
										return !canSubmit();
									},
									onPress: () => void submit(),
									get children() {
										return props.busy() ? "Adding..." : "Add tab";
									}
								})];
							}
						})
					];
				}
			});
		}
	});
}

//#endregion
//#region icons.tsx
function lucideSvg(body) {
	const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;
	return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}
const CHAT_ICONS = {
	smile: lucideSvg("<circle cx=\"12\" cy=\"12\" r=\"10\"/><path d=\"M8 14s1.5 2 4 2 4-2 4-2\"/><line x1=\"9\" x2=\"9.01\" y1=\"9\" y2=\"9\"/><line x1=\"15\" x2=\"15.01\" y1=\"9\" y2=\"9\"/>"),
	smilePlus: lucideSvg("<path d=\"M22 11v1a10 10 0 1 1-9-10\"/><path d=\"M8 14s1.5 2 4 2 4-2 4-2\"/><line x1=\"9\" x2=\"9.01\" y1=\"9\" y2=\"9\"/><line x1=\"15\" x2=\"15.01\" y1=\"9\" y2=\"9\"/><path d=\"M16 5h6\"/><path d=\"M19 2v6\"/>"),
	messageSquare: lucideSvg(`<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>`),
	pencil: lucideSvg("<path d=\"M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z\"/><path d=\"m15 5 4 4\"/>"),
	trash2: lucideSvg("<path d=\"M3 6h18\"/><path d=\"M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6\"/><path d=\"M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2\"/><line x1=\"10\" x2=\"10\" y1=\"11\" y2=\"17\"/><line x1=\"14\" x2=\"14\" y1=\"11\" y2=\"17\"/>"),
	sendHorizontal: lucideSvg("<path d=\"M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z\"/><path d=\"M6 12h16\"/>"),
	atSign: lucideSvg(`<circle cx="12" cy="12" r="4"/><path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8"/>`),
	sparkles: lucideSvg(`<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/>`),
	chevronRight: lucideSvg(`<path d="m9 18 6-6-6-6"/>`),
	plus: lucideSvg(`<path d="M5 12h14"/><path d="M12 5v14"/>`)
};
function ChatIcon(props) {
	const size = props.size ?? 14;
	return (() => {
		const __nsh_hv0 = element("image");
		bindProp(__nsh_hv0, "src", () => CHAT_ICONS[props.name]);
		bindProp(__nsh_hv0, "class", () => `shrink-0 ${props.class ?? "tint-muted-foreground"}`);
		prop(__nsh_hv0, "style", {
			width: size,
			height: size
		});
		prop(__nsh_hv0, "accessibilityLabel", "");
		return __nsh_hv0;
	})();
}

//#endregion
//#region components/Composer.tsx
const __nsh_ht0$3 = template([
	"text",
	{ class: "text-xs font-medium uppercase tracking-wider text-muted-foreground" },
	"Mention"
]);
const __nsh_ht1$2 = template([
	"text",
	{ class: "text-xs text-muted-foreground" },
	"Agents join this thread"
]);
const __nsh_ht2$1 = template([
	"text",
	{ class: "text-xs text-muted-foreground" },
	"Searching people & agents..."
]);
const __nsh_ht3 = template([
	"text",
	{ class: "text-xs text-muted-foreground px-2.5 py-2" },
	"No matching users"
]);
function Composer(props) {
	const text = signal("");
	const caret = signal(0);
	const sending = signal(false);
	const emojiOpen = signal(false);
	const trackedMentions = signal(/* @__PURE__ */ new Map());
	const activeMention = () => findActiveMention(text(), caret());
	const suggestions = resource(() => {
		if (props.disabled) return null;
		const match = activeMention();
		return match ? match.query : null;
	}, async (query) => {
		const trimmed = query.trim();
		return (await props.listUsers(trimmed ? {
			query: trimmed,
			limit: 8
		} : { limit: 8 })).users;
	}, { initialValue: [] });
	const selectMention = (user) => {
		const match = activeMention();
		const current = text();
		const token = formatMentionToken(user);
		let nextText;
		let nextCaret;
		if (match) {
			nextText = `${current.slice(0, match.start)}${token} ${current.slice(match.end)}`;
			nextCaret = match.start + token.length + 1;
		} else {
			nextText = `${current}${current.length > 0 && !/\s$/.test(current) ? " " : ""}${token} `;
			nextCaret = nextText.length;
		}
		const nextMap = new Map(trackedMentions());
		nextMap.set(token, user.id);
		trackedMentions.set(nextMap);
		text.set(nextText);
		caret.set(nextCaret);
	};
	const insertEmoji = (emoji) => {
		const current = text();
		const pos = Math.min(Math.max(caret(), 0), current.length);
		const nextText = `${current.slice(0, pos)}${emoji}${current.slice(pos)}`;
		emojiOpen.set(false);
		text.set(nextText);
		caret.set(pos + emoji.length);
	};
	const submit = async () => {
		const body = text().trim();
		if (!body || sending() || props.disabled) return;
		const mentionIds = collectMentionIds(body, trackedMentions());
		sending.set(true);
		try {
			await props.onSend(body, mentionIds);
			text.set("");
			caret.set(0);
			trackedMentions.set(/* @__PURE__ */ new Map());
		} finally {
			sending.set(false);
		}
	};
	const mentionMatches = () => (suggestions() ?? []).filter((user) => !props.currentUserId || user.id !== props.currentUserId);
	const hasText = () => text().trim().length > 0;
	return (() => {
		const __nsh_hv0 = element("view");
		prop(__nsh_hv0, "class", "px-4 pb-4 pt-1 gap-2");
		const __nsh_hv12 = element("view");
		prop(__nsh_hv12, "class", "flex-row items-center gap-2 rounded-xl border border-border bg-muted/75 px-4 py-2 min-h-12");
		const __nsh_hv13 = element("view");
		prop(__nsh_hv13, "class", "flex-row items-center gap-1 self-center");
		insert(__nsh_hv13, [component(Popover, {
			get open() {
				return emojiOpen();
			},
			onOpenChange: ({ open }) => emojiOpen.set(open),
			placement: "top",
			align: "end",
			class: "w-72 p-2",
			get trigger() {
				return component(Button, {
					variant: "ghost",
					size: "sm",
					iconOnly: true,
					get disabled() {
						return props.disabled || sending();
					},
					tooltip: "Add emoji",
					accessibilityLabel: "Add emoji",
					class: "size-8 text-muted-foreground hover:text-foreground",
					get children() {
						return component(ChatIcon, {
							name: "smile",
							size: 20,
							class: "tint-foreground/80"
						});
					}
				});
			},
			get children() {
				return component(EmojiPicker, {
					columns: 8,
					placeholder: "Search emoji...",
					class: "h-64",
					onSelect: ({ emoji }) => insertEmoji(emoji),
					onCancel: () => emojiOpen.set(false)
				});
			}
		}), () => !platform.desktop && component(Button, {
			size: "xs",
			iconOnly: true,
			get variant() {
				return hasText() ? "default" : "ghost";
			},
			get loading() {
				return sending();
			},
			get disabled() {
				return !hasText() || props.disabled || sending();
			},
			onPress: () => void submit(),
			accessibilityLabel: "Send message",
			class: "size-7",
			get children() {
				return component(ChatIcon, {
					name: "sendHorizontal",
					size: 15,
					get class() {
						return hasText() ? "tint-primary-foreground" : "tint-muted-foreground";
					}
				});
			}
		})]);
		append(__nsh_hv12, __nsh_hv13);
		insert(__nsh_hv12, component(Textarea, {
			get value() {
				return text();
			},
			variant: "unstyled",
			size: "md",
			submitBehavior: "submit",
			get disabled() {
				return props.disabled || sending();
			},
			get placeholder() {
				return props.placeholder;
			},
			get accessibilityLabel() {
				return props.placeholder;
			},
			class: "flex-1 max-h-44 text-sm py-0",
			onChange: ({ value }) => {
				text.set(value);
				caret.set(value.length);
			},
			onSelectionChange: ({ end }) => caret.set(end),
			onSubmit: () => void submit()
		}), __nsh_hv13);
		append(__nsh_hv0, __nsh_hv12);
		insert(__nsh_hv0, () => activeMention() !== null && (() => {
			const __nsh_hv1 = element("view");
			prop(__nsh_hv1, "class", "rounded-xl border border-border bg-popover p-1.5 gap-0.5 shadow-lg");
			const __nsh_hv2 = element("view");
			prop(__nsh_hv2, "class", "flex-row items-center justify-between px-2.5 py-1.5");
			const __nsh_hv3 = clone(__nsh_ht0$3);
			append(__nsh_hv2, __nsh_hv3);
			insert(__nsh_hv2, () => props.inThread && clone(__nsh_ht1$2));
			append(__nsh_hv1, __nsh_hv2);
			insert(__nsh_hv1, [
				() => suggestions.loading() && mentionMatches().length === 0 && (() => {
					const __nsh_hv4 = element("view");
					prop(__nsh_hv4, "class", "flex-row items-center gap-2 px-2.5 py-2");
					const __nsh_hv5 = clone(__nsh_ht2$1);
					append(__nsh_hv4, __nsh_hv5);
					insert(__nsh_hv4, component(Spinner, { size: "xs" }), __nsh_hv5);
					return __nsh_hv4;
				})(),
				() => !suggestions.loading() && mentionMatches().length === 0 && clone(__nsh_ht3),
				() => mentionMatches().map((user) => {
					const isAgent = user.kind === "agent";
					return (() => {
						const __nsh_hv6 = element("view");
						prop(__nsh_hv6, "role", "button");
						prop(__nsh_hv6, "onPress", () => selectMention(user));
						prop(__nsh_hv6, "class", "flex-row items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg hover:bg-accent transition-colors");
						const __nsh_hv7 = element("view");
						prop(__nsh_hv7, "class", "flex-row items-center gap-2.5 min-w-0");
						const __nsh_hv8 = element("text");
						prop(__nsh_hv8, "class", "text-sm font-medium text-foreground truncate");
						insert(__nsh_hv8, () => user.displayName);
						append(__nsh_hv7, __nsh_hv8);
						insert(__nsh_hv7, component(Avatar, {
							size: "xs",
							get name() {
								return user.displayName;
							},
							fallbackClass: isAgent ? "bg-primary/15 text-primary" : void 0,
							get children() {
								return isAgent && component(AvatarBadge, { class: "bg-primary" });
							}
						}), __nsh_hv8);
						insert(__nsh_hv7, () => user.email && (() => {
							const __nsh_hv9 = element("text");
							prop(__nsh_hv9, "class", "text-xs text-muted-foreground truncate");
							insert(__nsh_hv9, () => user.email);
							return __nsh_hv9;
						})());
						append(__nsh_hv6, __nsh_hv7);
						insert(__nsh_hv6, () => isAgent && (() => {
							const __nsh_hv10 = element("view");
							prop(__nsh_hv10, "class", "flex-row items-center gap-1 rounded-full bg-primary/12 border border-primary/25 px-2 py-0.5 shrink-0");
							const __nsh_hv11 = element("text");
							prop(__nsh_hv11, "class", "text-xs font-medium text-primary");
							insert(__nsh_hv11, () => props.inThread ? "Joins thread" : "Starts thread");
							append(__nsh_hv10, __nsh_hv11);
							insert(__nsh_hv10, component(ChatIcon, {
								name: "sparkles",
								size: 11,
								class: "tint-primary"
							}), __nsh_hv11);
							return __nsh_hv10;
						})());
						return __nsh_hv6;
					})();
				})
			]);
			return __nsh_hv1;
		})(), __nsh_hv12);
		return __nsh_hv0;
	})();
}

//#endregion
//#region components/MessageRow.tsx
const __nsh_ht0$2 = template([
	"text",
	{ class: "text-xs font-medium text-primary leading-none" },
	"Agent"
]);
const __nsh_ht1$1 = template([
	"text",
	{ class: "text-xs text-muted-foreground/70" },
	"(edited)"
]);
const QUICK_REACTIONS = [
	"👍",
	"❤️",
	"🎉",
	"👀",
	"🚀"
];
const MENTION_EXTENSIONS = [{
	name: "mention",
	pattern: "@\\[(?P<bracket>[^\\]]+)\\]|@(?P<handle>[A-Za-z0-9_.-]+)"
}];
function renderCustomNode(node) {
	if (node.name === "mention") {
		const label = node.attributes?.bracket ?? node.attributes?.handle ?? node.text ?? "";
		return (() => {
			const __nsh_hv0 = element("text");
			prop(__nsh_hv0, "class", "bg-primary/15 text-primary rounded px-1 py-0.5 font-medium");
			const __nsh_hv1 = text("@");
			append(__nsh_hv0, __nsh_hv1);
			insert(__nsh_hv0, label);
			return __nsh_hv0;
		})();
	}
	return (() => {
		const __nsh_hv2 = element("text");
		insert(__nsh_hv2, () => node.text ?? "");
		return __nsh_hv2;
	})();
}
function MessageRow(props) {
	const editing = signal(false);
	const draft = signal("");
	const saving = signal(false);
	const hovered = signal(false);
	const pickerOpen = signal(false);
	const inlinePickerOpen = signal(false);
	const menuOpen = signal(false);
	const author = () => props.users[props.message.author_id] ?? null;
	const authorName = () => author()?.displayName ?? props.message.author_id;
	const authorEmail = () => author()?.email ?? null;
	const isAgent = () => props.message.author_kind === "agent" || author()?.kind === "agent";
	const isAuthor = () => props.currentUserId !== null && props.currentUserId === props.message.author_id;
	const showHoverToolbar = computed(() => platform.desktop && !editing() && (hovered() || pickerOpen()));
	const reactionEntries = () => Object.entries(props.message.reactions).filter(([, ids]) => ids.length > 0);
	const activeStatuses = () => props.agentStatuses ?? [];
	const hasThreadSummary = () => !props.inThread && (props.message.reply_count > 0 || props.message.subscribed_agent_ids.length > 0 || activeStatuses().length > 0);
	const startEditing = () => {
		menuOpen.set(false);
		draft.set(props.message.body);
		editing.set(true);
	};
	const cancelEditing = () => {
		editing.set(false);
		draft.set("");
	};
	const commitEdit = async () => {
		const next = draft().trim();
		if (!next || saving() || props.disabled) return;
		if (next === props.message.body) {
			cancelEditing();
			return;
		}
		saving.set(true);
		try {
			await props.onEdit(props.message, next);
			editing.set(false);
		} finally {
			saving.set(false);
		}
	};
	const pickReaction = (emoji) => {
		pickerOpen.set(false);
		inlinePickerOpen.set(false);
		menuOpen.set(false);
		props.onToggleReaction(props.message, emoji);
	};
	const authorHoverContent = (() => {
		const __nsh_hv3 = element("view");
		prop(__nsh_hv3, "class", "flex-row items-start gap-3 p-1 w-60");
		const __nsh_hv4 = element("view");
		prop(__nsh_hv4, "class", "flex-1 min-w-0 gap-1");
		const __nsh_hv5 = element("view");
		prop(__nsh_hv5, "class", "flex-row items-center gap-1.5 flex-wrap");
		const __nsh_hv6 = element("text");
		prop(__nsh_hv6, "class", "text-sm font-semibold text-foreground");
		insert(__nsh_hv6, () => authorName());
		append(__nsh_hv5, __nsh_hv6);
		insert(__nsh_hv5, () => isAgent() && component(Badge, {
			variant: "secondary",
			get children() {
				return "Agent";
			}
		}));
		const __nsh_hv8 = element("text");
		prop(__nsh_hv8, "class", "text-xs text-muted-foreground");
		insert(__nsh_hv8, () => isAgent() ? "AI collaborator — @mention to start or join a thread." : "Workspace member");
		append(__nsh_hv4, __nsh_hv5);
		append(__nsh_hv4, __nsh_hv8);
		insert(__nsh_hv4, () => authorEmail() && (() => {
			const __nsh_hv7 = element("text");
			prop(__nsh_hv7, "class", "text-xs text-muted-foreground truncate");
			insert(__nsh_hv7, () => authorEmail());
			return __nsh_hv7;
		})(), __nsh_hv8);
		append(__nsh_hv3, __nsh_hv4);
		insert(__nsh_hv3, component(Avatar, {
			size: "lg",
			get name() {
				return authorName();
			},
			get fallbackClass() {
				return isAgent() ? "bg-primary/15 text-primary" : void 0;
			},
			get children() {
				return isAgent() && component(AvatarBadge, { class: "bg-primary" });
			}
		}), __nsh_hv4);
		return __nsh_hv3;
	})();
	const rowContent = (() => {
		const __nsh_hv9 = element("view");
		bindProp(__nsh_hv9, "class", () => `group relative flex-row items-start gap-3 px-5 transition-colors duration-100 hover:bg-muted/30 ${props.grouped ? "py-0.5" : "pt-3 pb-1"}`);
		prop(__nsh_hv9, "onMouseEnter", () => hovered.set(true));
		prop(__nsh_hv9, "onMouseLeave", () => hovered.set(false));
		const __nsh_hv10 = element("view");
		prop(__nsh_hv10, "class", "w-11 shrink-0 items-center pt-0.5");
		insert(__nsh_hv10, () => props.grouped ? (() => {
			const __nsh_hv11 = element("text");
			prop(__nsh_hv11, "class", "text-xs font-mono tabular-nums text-muted-foreground/70 opacity-0 group-hover:opacity-100 transition-opacity pt-0.5");
			insert(__nsh_hv11, () => formatTime(props.message.created_at));
			return __nsh_hv11;
		})() : component(HoverCard, {
			openDelay: 450,
			closeDelay: 200,
			placement: "right",
			align: "start",
			get trigger() {
				return component(Avatar, {
					size: "lg",
					get name() {
						return authorName();
					},
					get fallbackClass() {
						return isAgent() ? "bg-primary/15 text-primary" : void 0;
					},
					get children() {
						return isAgent() && component(AvatarBadge, { class: "bg-primary" });
					}
				});
			},
			get children() {
				return authorHoverContent;
			}
		}));
		const __nsh_hv12 = element("view");
		prop(__nsh_hv12, "class", "flex-1 min-w-0 gap-1");
		insert(__nsh_hv12, [
			() => !props.grouped && (() => {
				const __nsh_hv13 = element("view");
				prop(__nsh_hv13, "class", "flex-row items-baseline gap-2 flex-wrap min-w-0");
				const __nsh_hv17 = element("text");
				prop(__nsh_hv17, "class", "text-xs text-muted-foreground/80 tabular-nums");
				insert(__nsh_hv17, () => formatTime(props.message.created_at));
				append(__nsh_hv13, __nsh_hv17);
				insert(__nsh_hv13, [component(HoverCard, {
					openDelay: 450,
					closeDelay: 200,
					placement: "top",
					align: "start",
					get trigger() {
						return (() => {
							const __nsh_hv14 = element("text");
							prop(__nsh_hv14, "class", "text-sm font-semibold text-foreground hover:underline");
							insert(__nsh_hv14, () => authorName());
							return __nsh_hv14;
						})();
					},
					get children() {
						return authorHoverContent;
					}
				}), () => isAgent() && (() => {
					const __nsh_hv15 = element("view");
					prop(__nsh_hv15, "class", "flex-row items-center gap-1 rounded-full bg-primary/12 border border-primary/25 px-2 py-0.5");
					const __nsh_hv16 = clone(__nsh_ht0$2);
					append(__nsh_hv15, __nsh_hv16);
					insert(__nsh_hv15, component(ChatIcon, {
						name: "sparkles",
						size: 11,
						class: "tint-primary"
					}), __nsh_hv16);
					return __nsh_hv15;
				})()], __nsh_hv17);
				insert(__nsh_hv13, () => props.message.edited_at !== null && clone(__nsh_ht1$1));
				return __nsh_hv13;
			})(),
			() => editing() ? (() => {
				const __nsh_hv18 = element("view");
				prop(__nsh_hv18, "class", "gap-2 rounded-xl border border-ring/50 bg-card p-2.5 shadow-sm");
				const __nsh_hv19 = element("view");
				prop(__nsh_hv19, "class", "flex-row items-center justify-end gap-2 pt-1 border-t border-border/60");
				insert(__nsh_hv19, [component(Button, {
					variant: "ghost",
					size: "xs",
					get disabled() {
						return saving();
					},
					onPress: cancelEditing,
					get children() {
						return "Cancel";
					}
				}), component(Button, {
					size: "xs",
					get loading() {
						return saving();
					},
					get disabled() {
						return !draft().trim() || props.disabled;
					},
					onPress: () => void commitEdit(),
					get children() {
						return "Save changes";
					}
				})]);
				append(__nsh_hv18, __nsh_hv19);
				insert(__nsh_hv18, component(Textarea, {
					get value() {
						return draft();
					},
					variant: "unstyled",
					size: "sm",
					submitBehavior: "submit",
					get disabled() {
						return saving() || props.disabled;
					},
					onChange: ({ value }) => draft.set(value),
					onSubmit: () => void commitEdit(),
					accessibilityLabel: "Edit message",
					class: "max-h-40"
				}), __nsh_hv19);
				return __nsh_hv18;
			})() : (() => {
				const __nsh_hv20 = element("view");
				prop(__nsh_hv20, "class", "min-w-0");
				insert(__nsh_hv20, [component(TextView, {
					get markdown() {
						return props.message.body;
					},
					options: {
						preserveLineBreaks: true,
						html: false
					},
					extensions: MENTION_EXTENSIONS,
					renderCustom: renderCustomNode,
					codeBlockActions: [{ id: "copy" }],
					selectable: true,
					class: "text-sm leading-relaxed text-foreground/95"
				}), () => props.grouped && props.message.edited_at !== null && clone(__nsh_ht1$1)]);
				return __nsh_hv20;
			})(),
			() => reactionEntries().length > 0 && (() => {
				const __nsh_hv21 = element("view");
				prop(__nsh_hv21, "class", "flex-row flex-wrap items-center gap-1.5 pt-1");
				insert(__nsh_hv21, [() => reactionEntries().map(([emoji, userIds]) => {
					const reacted = props.currentUserId !== null && userIds.includes(props.currentUserId);
					return (() => {
						const __nsh_hv22 = element("view");
						prop(__nsh_hv22, "role", "button");
						bindProp(__nsh_hv22, "accessibilityLabel", () => `Toggle ${emoji} reaction (${userIds.length})`);
						prop(__nsh_hv22, "accessibilityState", { selected: reacted });
						prop(__nsh_hv22, "onPress", () => {
							if (!props.disabled) props.onToggleReaction(props.message, emoji);
						});
						prop(__nsh_hv22, "class", `h-7 flex-row items-center gap-1.5 rounded-lg px-2.5 border transition-colors duration-100 ${reacted ? "bg-primary/12 border-primary/45 text-primary" : "bg-card/80 border-border hover:border-foreground/25 hover:bg-accent/50"}`);
						const __nsh_hv23 = element("text");
						prop(__nsh_hv23, "class", "text-[13px] leading-none");
						insert(__nsh_hv23, emoji);
						const __nsh_hv24 = element("text");
						prop(__nsh_hv24, "class", `text-xs font-semibold tabular-nums ${reacted ? "text-primary" : "text-muted-foreground"}`);
						insert(__nsh_hv24, () => String(userIds.length));
						append(__nsh_hv22, __nsh_hv23);
						append(__nsh_hv22, __nsh_hv24);
						return __nsh_hv22;
					})();
				}), () => platform.desktop && !props.disabled && component(Popover, {
					get open() {
						return inlinePickerOpen();
					},
					onOpenChange: ({ open }) => inlinePickerOpen.set(open),
					placement: "bottom",
					align: "start",
					class: "w-72 p-2 gap-2",
					get trigger() {
						return (() => {
							const __nsh_hv25 = element("view");
							prop(__nsh_hv25, "role", "button");
							prop(__nsh_hv25, "accessibilityLabel", "Add reaction");
							prop(__nsh_hv25, "class", "h-6 w-6 rounded-full border border-transparent hover:border-border hover:bg-accent/60 items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity");
							insert(__nsh_hv25, component(ChatIcon, {
								name: "smilePlus",
								size: 13,
								class: "tint-muted-foreground"
							}));
							return __nsh_hv25;
						})();
					},
					get children() {
						return [(() => {
							const __nsh_hv26 = element("view");
							prop(__nsh_hv26, "class", "flex-row items-center justify-around gap-1 pb-1.5 border-b border-border");
							insert(__nsh_hv26, () => QUICK_REACTIONS.map((emoji) => component(Button, {
								variant: "ghost",
								size: "xs",
								onPress: () => pickReaction(emoji),
								accessibilityLabel: `React with ${emoji}`,
								get children() {
									return emoji;
								}
							})));
							return __nsh_hv26;
						})(), component(EmojiPicker, {
							columns: 8,
							placeholder: "Search emoji...",
							class: "h-56",
							onSelect: ({ emoji }) => pickReaction(emoji),
							onCancel: () => inlinePickerOpen.set(false)
						})];
					}
				})]);
				return __nsh_hv21;
			})(),
			() => hasThreadSummary() && props.onOpenThread && (() => {
				const __nsh_hv27 = element("view");
				prop(__nsh_hv27, "class", "pt-1.5");
				const __nsh_hv28 = element("view");
				prop(__nsh_hv28, "role", "button");
				prop(__nsh_hv28, "accessibilityLabel", "Open thread");
				prop(__nsh_hv28, "onPress", () => props.onOpenThread(props.message));
				prop(__nsh_hv28, "class", "flex-row items-center gap-2.5 self-start max-w-full rounded-lg border border-transparent hover:border-border hover:bg-card/80 px-2 py-1.5 -ml-2 transition-colors duration-150");
				const __nsh_hv29 = element("text");
				prop(__nsh_hv29, "class", "text-xs font-semibold text-primary");
				insert(__nsh_hv29, () => props.message.reply_count === 0 ? "View thread" : props.message.reply_count === 1 ? "1 reply" : `${props.message.reply_count} replies`);
				append(__nsh_hv28, __nsh_hv29);
				insert(__nsh_hv28, () => props.message.reply_author_ids.length > 0 && component(AvatarGroup, {
					size: "sm",
					limit: 3,
					get children() {
						return props.message.reply_author_ids.map((uid) => component(Avatar, {
							size: "sm",
							get name() {
								return props.users[uid]?.displayName ?? uid;
							},
							get fallbackClass() {
								return props.users[uid]?.kind === "agent" ? "bg-primary/15 text-primary" : void 0;
							}
						}));
					}
				}), __nsh_hv29);
				insert(__nsh_hv28, [
					() => props.message.last_reply_at !== null && (() => {
						const __nsh_hv30 = element("text");
						prop(__nsh_hv30, "class", "text-xs text-muted-foreground");
						const __nsh_hv31 = text("Last reply ");
						append(__nsh_hv30, __nsh_hv31);
						insert(__nsh_hv30, () => formatRelativeTime(props.message.last_reply_at));
						return __nsh_hv30;
					})(),
					() => activeStatuses().map((status) => {
						const label = `${props.users[status.agent_id]?.displayName ?? status.agent_id}: ${status.summary || status.state}`;
						return (() => {
							const __nsh_hv32 = element("view");
							prop(__nsh_hv32, "class", "flex-row items-center gap-1.5 pl-1 border-l border-border");
							insert(__nsh_hv32, [() => (status.state === "thinking" || status.state === "working") && component(Spinner, { size: "xs" }), () => status.state === "thinking" || status.state === "working" ? component(Shimmer, {
								class: "text-xs",
								get children() {
									return label;
								}
							}) : (() => {
								const __nsh_hv33 = element("text");
								prop(__nsh_hv33, "class", "text-xs text-muted-foreground");
								insert(__nsh_hv33, label);
								return __nsh_hv33;
							})()]);
							return __nsh_hv32;
						})();
					}),
					component(ChatIcon, {
						name: "chevronRight",
						size: 13,
						class: "tint-muted-foreground opacity-0 group-hover:opacity-100 transition-opacity ml-0.5"
					})
				]);
				append(__nsh_hv27, __nsh_hv28);
				return __nsh_hv27;
			})()
		]);
		append(__nsh_hv9, __nsh_hv10);
		append(__nsh_hv9, __nsh_hv12);
		insert(__nsh_hv9, () => showHoverToolbar() && (() => {
			const __nsh_hv34 = element("view");
			prop(__nsh_hv34, "class", "absolute right-5 -top-2.5 z-10 rounded-lg border border-border bg-popover p-0.5 shadow-md");
			insert(__nsh_hv34, component(ButtonGroup, { get children() {
				return [
					component(Popover, {
						get open() {
							return pickerOpen();
						},
						onOpenChange: ({ open }) => pickerOpen.set(open),
						placement: "bottom",
						align: "end",
						class: "w-72 p-2 gap-2",
						get trigger() {
							return component(Button, {
								variant: "ghost",
								size: "xs",
								iconOnly: true,
								get disabled() {
									return props.disabled;
								},
								tooltip: "Add reaction",
								accessibilityLabel: "Add reaction",
								class: "size-7",
								get children() {
									return component(ChatIcon, {
										name: "smilePlus",
										size: 14,
										class: "tint-foreground"
									});
								}
							});
						},
						get children() {
							return [(() => {
								const __nsh_hv35 = element("view");
								prop(__nsh_hv35, "class", "flex-row items-center justify-around gap-1 pb-1.5 border-b border-border");
								insert(__nsh_hv35, () => QUICK_REACTIONS.map((emoji) => component(Button, {
									variant: "ghost",
									size: "xs",
									onPress: () => pickReaction(emoji),
									accessibilityLabel: `React with ${emoji}`,
									get children() {
										return emoji;
									}
								})));
								return __nsh_hv35;
							})(), component(EmojiPicker, {
								columns: 8,
								placeholder: "Search emoji...",
								class: "h-56",
								onSelect: ({ emoji }) => pickReaction(emoji),
								onCancel: () => pickerOpen.set(false)
							})];
						}
					}),
					() => !props.inThread && props.onOpenThread && component(Button, {
						variant: "ghost",
						size: "xs",
						iconOnly: true,
						get disabled() {
							return props.disabled;
						},
						onPress: () => props.onOpenThread(props.message),
						tooltip: "Reply in thread",
						accessibilityLabel: "Reply in thread",
						class: "size-7",
						get children() {
							return component(ChatIcon, {
								name: "messageSquare",
								size: 14,
								class: "tint-foreground"
							});
						}
					}),
					() => isAuthor() && component(Button, {
						variant: "ghost",
						size: "xs",
						iconOnly: true,
						get disabled() {
							return props.disabled;
						},
						onPress: startEditing,
						tooltip: "Edit message",
						accessibilityLabel: "Edit message",
						class: "size-7",
						get children() {
							return component(ChatIcon, {
								name: "pencil",
								size: 13,
								class: "tint-foreground"
							});
						}
					}),
					() => isAuthor() && component(Button, {
						variant: "ghost",
						size: "xs",
						iconOnly: true,
						get disabled() {
							return props.disabled;
						},
						onPress: () => void props.onDelete(props.message),
						tooltip: "Delete message",
						accessibilityLabel: "Delete message",
						class: "size-7 hover:bg-destructive/15",
						get children() {
							return component(ChatIcon, {
								name: "trash2",
								size: 13,
								class: "tint-destructive"
							});
						}
					})
				];
			} }));
			return __nsh_hv34;
		})());
		return __nsh_hv9;
	})();
	return component(ContextMenu, {
		get open() {
			return menuOpen();
		},
		onOpenChange: ({ open }) => menuOpen.set(open),
		get disabled() {
			return props.disabled || editing();
		},
		trigger: rowContent,
		get children() {
			return [
				(() => {
					const __nsh_hv36 = element("view");
					prop(__nsh_hv36, "class", "flex-row items-center justify-around gap-1 px-2 py-1.5");
					insert(__nsh_hv36, () => QUICK_REACTIONS.map((emoji) => component(Button, {
						variant: "ghost",
						size: "sm",
						onPress: () => pickReaction(emoji),
						accessibilityLabel: `React with ${emoji}`,
						get children() {
							return emoji;
						}
					})));
					return __nsh_hv36;
				})(),
				component(DropdownMenuSeparator, {}),
				() => !props.inThread && props.onOpenThread && component(DropdownMenuItem, {
					onSelect: () => {
						menuOpen.set(false);
						props.onOpenThread(props.message);
					},
					get children() {
						return "Reply in thread";
					}
				}),
				() => isAuthor() && component(DropdownMenuItem, {
					onSelect: startEditing,
					get children() {
						return "Edit message";
					}
				}),
				() => isAuthor() && component(DropdownMenuItem, {
					icon: "trash-2",
					variant: "destructive",
					onSelect: () => {
						menuOpen.set(false);
						props.onDelete(props.message);
					},
					get children() {
						return "Delete message";
					}
				})
			];
		}
	});
}

//#endregion
//#region components/ThreadPanel.tsx
const __nsh_ht0$1 = template([
	"text",
	{ class: "text-sm font-semibold text-foreground" },
	"Thread"
]);
const __nsh_ht1 = template([
	"text",
	{ class: "text-xs text-muted-foreground" },
	"Auto-prompting"
]);
const __nsh_ht2 = template([
	"text",
	{ class: "text-xs text-muted-foreground" },
	"Loading older replies..."
]);
function ThreadSkeleton() {
	return (() => {
		const __nsh_hv0 = element("view");
		prop(__nsh_hv0, "class", "flex-1 p-5 gap-4");
		insert(__nsh_hv0, () => [
			0,
			1,
			2
		].map(() => (() => {
			const __nsh_hv1 = element("view");
			prop(__nsh_hv1, "class", "flex-row items-start gap-3");
			const __nsh_hv2 = element("view");
			prop(__nsh_hv2, "class", "flex-1 gap-2 pt-1");
			insert(__nsh_hv2, [
				component(Skeleton, { class: "h-3 w-28 rounded" }),
				component(Skeleton, { class: "h-3.5 w-full rounded" }),
				component(Skeleton, { class: "h-3.5 w-2/3 rounded" })
			]);
			append(__nsh_hv1, __nsh_hv2);
			insert(__nsh_hv1, component(Skeleton, { class: "size-9 rounded-full shrink-0" }), __nsh_hv2);
			return __nsh_hv1;
		})()));
		return __nsh_hv0;
	})();
}
function ThreadPanel(props) {
	let listRef = null;
	const rows = () => buildTimelineRows(props.replies);
	const subscribedAgents = () => props.parent.subscribed_agent_ids;
	const repliesReady = computed(() => props.repliesLoaded);
	const handleReply = async (body, mentionIds) => {
		await props.onReply(body, mentionIds);
		listRef?.scrollToEnd({ animated: true });
	};
	const replyHint = () => {
		if (subscribedAgents().length > 0) return `Replies auto-prompt ${subscribedAgents().map((id) => `@${props.users[id]?.displayName ?? id}`).join(", ")}`;
	};
	return (() => {
		const __nsh_hv3 = element("view");
		prop(__nsh_hv3, "class", "flex-1 bg-card");
		const __nsh_hv4 = element("view");
		prop(__nsh_hv4, "class", "h-11 flex-row items-center justify-between gap-2 px-4 border-b border-border bg-card");
		const __nsh_hv5 = element("view");
		prop(__nsh_hv5, "class", "flex-row items-center gap-2 min-w-0");
		const __nsh_hv6 = clone(__nsh_ht0$1);
		append(__nsh_hv5, __nsh_hv6);
		insert(__nsh_hv5, [() => props.compact && component(Button, {
			variant: "ghost",
			size: "xs",
			icon: "chevron-left",
			get onPress() {
				return props.onClose;
			},
			accessibilityLabel: "Back to chat",
			get children() {
				return "Back";
			}
		}), component(ChatIcon, {
			name: "messageSquare",
			size: 14,
			class: "tint-foreground/80"
		})], __nsh_hv6);
		append(__nsh_hv4, __nsh_hv5);
		insert(__nsh_hv4, component(Button, {
			variant: "ghost",
			size: "xs",
			icon: "x",
			iconOnly: true,
			get onPress() {
				return props.onClose;
			},
			tooltip: "Close thread",
			accessibilityLabel: "Close thread",
			class: "text-muted-foreground hover:text-foreground"
		}));
		append(__nsh_hv3, __nsh_hv4);
		insert(__nsh_hv3, [
			() => subscribedAgents().length > 0 && (() => {
				const __nsh_hv7 = element("view");
				prop(__nsh_hv7, "class", "flex-row items-center flex-wrap gap-1.5 px-4 py-2 border-b border-border/60 bg-primary/5");
				const __nsh_hv8 = clone(__nsh_ht1);
				append(__nsh_hv7, __nsh_hv8);
				insert(__nsh_hv7, component(ChatIcon, {
					name: "sparkles",
					size: 12,
					class: "tint-primary"
				}), __nsh_hv8);
				insert(__nsh_hv7, () => subscribedAgents().map((agentId) => (() => {
					const __nsh_hv9 = element("text");
					prop(__nsh_hv9, "class", "text-xs font-medium text-primary");
					const __nsh_hv10 = text("@");
					append(__nsh_hv9, __nsh_hv10);
					insert(__nsh_hv9, () => props.users[agentId]?.displayName ?? agentId);
					return __nsh_hv9;
				})()));
				return __nsh_hv7;
			})(),
			() => !repliesReady() ? component(ThreadSkeleton, {}) : component(list, {
				ref: (node) => {
					listRef = node;
				},
				get each() {
					return rows();
				},
				keyExtractor: (row) => row.key,
				estimatedItemSize: 72,
				initialScrollAtEnd: true,
				maintainVisibleContentPosition: {
					autoscrollToBottomThreshold: 80,
					animated: true
				},
				onLoadMoreAtStart: () => void props.onLoadOlder(),
				loadMoreAtStartThreshold: .5,
				class: "flex-1",
				contentClass: "pb-2",
				get header() {
					return (() => {
						const __nsh_hv11 = element("view");
						prop(__nsh_hv11, "class", "gap-1 pb-1");
						const __nsh_hv12 = element("view");
						prop(__nsh_hv12, "class", "flex-row items-center gap-3 px-5 py-2");
						const __nsh_hv13 = element("text");
						prop(__nsh_hv13, "class", "text-xs font-medium text-muted-foreground shrink-0");
						insert(__nsh_hv13, () => props.parent.reply_count === 0 ? "No replies yet" : props.parent.reply_count === 1 ? "1 reply" : `${props.parent.reply_count} replies`);
						append(__nsh_hv12, __nsh_hv13);
						insert(__nsh_hv12, component(Separator, { class: "flex-1" }));
						append(__nsh_hv11, __nsh_hv12);
						insert(__nsh_hv11, component(MessageRow, {
							get message() {
								return props.parent;
							},
							grouped: false,
							get users() {
								return props.users;
							},
							get currentUserId() {
								return props.currentUserId;
							},
							get disabled() {
								return props.disabled;
							},
							inThread: true,
							get onEdit() {
								return props.onEdit;
							},
							get onDelete() {
								return props.onDelete;
							},
							get onToggleReaction() {
								return props.onToggleReaction;
							}
						}), __nsh_hv12);
						insert(__nsh_hv11, () => props.loadingOlder && (() => {
							const __nsh_hv14 = element("view");
							prop(__nsh_hv14, "class", "flex-row items-center justify-center gap-2 py-2");
							const __nsh_hv15 = clone(__nsh_ht2);
							append(__nsh_hv14, __nsh_hv15);
							insert(__nsh_hv14, component(Spinner, { size: "xs" }), __nsh_hv15);
							return __nsh_hv14;
						})());
						return __nsh_hv11;
					})();
				},
				get footer() {
					return props.agentStatuses.length > 0 ? (() => {
						const __nsh_hv16 = element("view");
						prop(__nsh_hv16, "class", "px-5 py-2.5 gap-2");
						insert(__nsh_hv16, () => props.agentStatuses.map((status) => {
							const agentName = props.users[status.agent_id]?.displayName ?? status.agent_id;
							const active = status.state === "thinking" || status.state === "working";
							if (status.state === "error") return component(Alert, {
								variant: "destructive",
								icon: "triangle-alert",
								get children() {
									return component(AlertDescription, { get children() {
										return [
											agentName,
											": ",
											() => status.summary || "Encountered an error",
											() => status.detail ? ` — ${status.detail}` : ""
										];
									} });
								}
							});
							return (() => {
								const __nsh_hv17 = element("view");
								prop(__nsh_hv17, "class", "flex-row items-start gap-2.5 rounded-xl border border-primary/25 bg-primary/5 px-3.5 py-2.5");
								const __nsh_hv18 = element("view");
								prop(__nsh_hv18, "class", "pt-0.5");
								insert(__nsh_hv18, () => status.state === "done" ? component(Icon, {
									name: "circle-check",
									size: "xs"
								}) : component(Spinner, { size: "xs" }));
								const __nsh_hv19 = element("view");
								prop(__nsh_hv19, "class", "flex-1 min-w-0 gap-0.5");
								const __nsh_hv20 = element("view");
								prop(__nsh_hv20, "class", "flex-row items-center gap-1.5");
								const __nsh_hv21 = element("text");
								prop(__nsh_hv21, "class", "text-xs font-semibold text-foreground");
								insert(__nsh_hv21, agentName);
								const __nsh_hv22 = element("text");
								prop(__nsh_hv22, "class", "text-xs text-primary font-medium");
								insert(__nsh_hv22, () => status.state);
								append(__nsh_hv20, __nsh_hv21);
								append(__nsh_hv20, __nsh_hv22);
								append(__nsh_hv19, __nsh_hv20);
								insert(__nsh_hv19, [() => status.summary.length > 0 && (active ? component(Shimmer, {
									class: "text-xs",
									get children() {
										return status.summary;
									}
								}) : (() => {
									const __nsh_hv23 = element("text");
									prop(__nsh_hv23, "class", "text-xs text-muted-foreground");
									insert(__nsh_hv23, () => status.summary);
									return __nsh_hv23;
								})()), () => status.detail && (() => {
									const __nsh_hv24 = element("text");
									prop(__nsh_hv24, "class", "text-xs text-muted-foreground/80");
									insert(__nsh_hv24, () => status.detail);
									return __nsh_hv24;
								})()]);
								append(__nsh_hv17, __nsh_hv18);
								append(__nsh_hv17, __nsh_hv19);
								return __nsh_hv17;
							})();
						}));
						return __nsh_hv16;
					})() : void 0;
				},
				get children() {
					return (row) => row().kind === "date" ? (() => {
						const __nsh_hv25 = element("view");
						prop(__nsh_hv25, "class", "flex-row items-center gap-3 px-5 py-2.5");
						const __nsh_hv26 = element("view");
						prop(__nsh_hv26, "class", "rounded-full border border-border bg-card px-2.5 py-0.5");
						const __nsh_hv27 = element("text");
						prop(__nsh_hv27, "class", "text-xs font-medium text-muted-foreground");
						insert(__nsh_hv27, () => row().label);
						append(__nsh_hv26, __nsh_hv27);
						append(__nsh_hv25, __nsh_hv26);
						insert(__nsh_hv25, component(Separator, { class: "flex-1" }), __nsh_hv26);
						insert(__nsh_hv25, component(Separator, { class: "flex-1" }));
						return __nsh_hv25;
					})() : component(MessageRow, {
						get message() {
							return row().message;
						},
						grouped: false,
						get users() {
							return props.users;
						},
						get currentUserId() {
							return props.currentUserId;
						},
						get disabled() {
							return props.disabled;
						},
						inThread: true,
						get onEdit() {
							return props.onEdit;
						},
						get onDelete() {
							return props.onDelete;
						},
						get onToggleReaction() {
							return props.onToggleReaction;
						}
					});
				}
			}),
			component(Composer, {
				placeholder: "Reply in thread",
				get hint() {
					return replyHint();
				},
				get disabled() {
					return props.disabled;
				},
				inThread: true,
				get currentUserId() {
					return props.currentUserId;
				},
				get listUsers() {
					return props.listUsers;
				},
				onSend: handleReply
			})
		]);
		return __nsh_hv3;
	})();
}

//#endregion
//#region frontend.tsx
const __nsh_ht0 = template([
	"text",
	{ class: "text-xs text-muted-foreground" },
	"Loading older messages..."
]);
const PAGE_SIZE = 50;
const MESSAGES_TAB_ID = "__messages__";
const VALID_ICON_NAMES = /* @__PURE__ */ new Set([
	"loader-circle",
	"plus",
	"arrow-right",
	"trash-2",
	"chevron-down",
	"check",
	"minus",
	"x",
	"circle-check",
	"info",
	"triangle-alert",
	"octagon-x",
	"chevron-right",
	"chevron-left",
	"ellipsis",
	"settings",
	"log-out",
	"layout-dashboard",
	"activity",
	"calendar",
	"eye",
	"eye-off",
	"search",
	"copy",
	"archive",
	"download",
	"tag",
	"user",
	"chevron-up",
	"folder",
	"file",
	"chevrons-up-down",
	"upload"
]);
function resolveTabIcon(icon) {
	if (icon && VALID_ICON_NAMES.has(icon)) return icon;
	return "folder";
}
function ChatSkeleton() {
	return (() => {
		const __nsh_hv0 = element("view");
		prop(__nsh_hv0, "class", "flex-1 px-5 py-6 gap-5");
		insert(__nsh_hv0, () => [
			0,
			1,
			2,
			3
		].map((i) => (() => {
			const __nsh_hv1 = element("view");
			prop(__nsh_hv1, "class", "flex-row items-start gap-3");
			const __nsh_hv2 = element("view");
			prop(__nsh_hv2, "class", "flex-1 gap-2 pt-0.5");
			const __nsh_hv3 = element("view");
			prop(__nsh_hv3, "class", "flex-row items-center gap-2");
			insert(__nsh_hv3, [component(Skeleton, { class: "h-3.5 w-28 rounded" }), component(Skeleton, { class: "h-3 w-12 rounded" })]);
			append(__nsh_hv2, __nsh_hv3);
			insert(__nsh_hv2, [component(Skeleton, { class: `h-3.5 rounded ${i % 2 === 0 ? "w-5/6" : "w-3/5"}` }), () => i % 2 === 0 && component(Skeleton, { class: "h-3.5 w-2/5 rounded" })]);
			append(__nsh_hv1, __nsh_hv2);
			insert(__nsh_hv1, component(Skeleton, { class: "size-9 rounded-full shrink-0" }), __nsh_hv2);
			return __nsh_hv1;
		})()));
		return __nsh_hv0;
	})();
}
function App() {
	const { rpc, linkState, currentUser, onEvent, listUsers, useUsers } = useCanopy();
	const activeTabId = signal(MESSAGES_TAB_ID);
	const addTabOpen = signal(false);
	const tabBusy = signal(false);
	const activeThreadId = signal(null);
	const threadWidth = signal(420);
	const loadingOlderMain = signal(false);
	const loadingOlderThread = signal(false);
	const error = signal(null);
	let mainListRef = null;
	const compact = () => horizontalSizeClass() === "compact";
	const isDisconnected = () => linkState() !== "connected";
	const allowedTabPlugins = resource(() => linkState() === "connected" ? true : null, async () => await rpc.allowed_tab_plugins() ?? [], { initialValue: [] });
	const childTabs = resource(() => linkState() === "connected" ? true : null, async () => await rpc.list_tabs() ?? [], { initialValue: [] });
	const mainMessages = resource(() => linkState() === "connected" ? true : null, async () => MessageStore.fromPage(await rpc.list_messages(PAGE_SIZE)));
	const agentStatuses = resource(() => linkState() === "connected" ? true : null, async () => AgentStatusStore.fromList(await rpc.list_agent_statuses()), { initialValue: new AgentStatusStore() });
	const threadReplies = resource(() => linkState() === "connected" && activeThreadId() ? activeThreadId() : null, async (threadId) => MessageStore.fromPage(await rpc.list_thread(threadId, PAGE_SIZE)));
	onEvent((event) => {
		switch (event.name) {
			case "chat.message_created":
			case "chat.message_updated": {
				const store = mainMessages();
				if (store) mainMessages.mutate(store.upsert(event.payload));
				break;
			}
			case "chat.message_deleted": {
				const store = mainMessages();
				if (store) mainMessages.mutate(store.remove(event.payload.id));
				if (activeThreadId() === event.payload.id) activeThreadId.set(null);
				break;
			}
			case "chat.reply_created":
			case "chat.reply_updated":
				if (event.payload.thread_id && event.payload.thread_id === activeThreadId()) {
					const store = threadReplies();
					if (store) threadReplies.mutate(store.upsert(event.payload));
				}
				break;
			case "chat.reply_deleted":
				if (event.payload.thread_id && event.payload.thread_id === activeThreadId()) {
					const store = threadReplies();
					if (store) threadReplies.mutate(store.remove(event.payload.id));
				}
				break;
			case "chat.agent_status_updated": {
				const store = agentStatuses() ?? new AgentStatusStore();
				agentStatuses.mutate(store.upsert(event.payload));
				break;
			}
			case "chat.tab_created": {
				const next = (childTabs() ?? []).filter((t) => t.plugin.instance_id !== event.payload.plugin.instance_id);
				childTabs.mutate([...next, event.payload]);
				break;
			}
			case "chat.tab_deleted": {
				const existing = childTabs() ?? [];
				childTabs.mutate(existing.filter((t) => t.plugin.instance_id !== event.payload.plugin.instance_id));
				if (activeTabId() === event.payload.plugin.instance_id) activeTabId.set(MESSAGES_TAB_ID);
				break;
			}
		}
	});
	const orderedMain = () => mainMessages()?.ordered() ?? [];
	const mainRows = () => buildTimelineRows(orderedMain());
	const orderedReplies = () => threadReplies()?.ordered() ?? [];
	const tabs = () => childTabs() ?? [];
	const activeTab = () => tabs().find((t) => t.plugin.instance_id === activeTabId()) ?? null;
	const showTabBar = () => allowedTabPlugins().length > 0 || tabs().length > 0;
	const activeParent = () => {
		const id = activeThreadId();
		return id ? mainMessages()?.get(id) ?? null : null;
	};
	const referencedUserIds = () => {
		const ids = /* @__PURE__ */ new Set();
		const collectFromMessage = (msg) => {
			if (msg.author_id) ids.add(msg.author_id);
			for (const uid of msg.mention_ids) ids.add(uid);
			for (const uid of msg.reply_author_ids) ids.add(uid);
			for (const uid of msg.subscribed_agent_ids) ids.add(uid);
			for (const reactors of Object.values(msg.reactions)) for (const uid of reactors) ids.add(uid);
		};
		for (const msg of orderedMain()) collectFromMessage(msg);
		for (const msg of orderedReplies()) collectFromMessage(msg);
		const statusStore = agentStatuses();
		if (statusStore) for (const status of statusStore.statuses.values()) ids.add(status.agent_id);
		return Array.from(ids);
	};
	const users = useUsers(referencedUserIds);
	const openAddTabDialog = () => {
		error.set(null);
		addTabOpen.set(true);
	};
	const createTab = async (submission) => {
		if (tabBusy() || isDisconnected()) return;
		tabBusy.set(true);
		error.set(null);
		try {
			const created = await rpc.create_tab(submission.name, submission.plugin.name, submission.plugin.version, submission.plugin.label, Object.keys(submission.userConfig).length > 0 ? submission.userConfig : void 0);
			const existing = tabs().filter((t) => t.plugin.instance_id !== created.plugin.instance_id);
			childTabs.mutate([...existing, created]);
			activeTabId.set(created.plugin.instance_id);
			addTabOpen.set(false);
		} catch (err) {
			error.set(formatError(err));
		} finally {
			tabBusy.set(false);
		}
	};
	const deleteTab = async (tab) => {
		if (tabBusy() || isDisconnected()) return;
		tabBusy.set(true);
		error.set(null);
		try {
			await rpc.delete_tab(tab.plugin.instance_id);
			childTabs.mutate(tabs().filter((t) => t.plugin.instance_id !== tab.plugin.instance_id));
			if (activeTabId() === tab.plugin.instance_id) activeTabId.set(MESSAGES_TAB_ID);
		} catch (err) {
			error.set(formatError(err));
		} finally {
			tabBusy.set(false);
		}
	};
	const loadOlderMain = async () => {
		const store = mainMessages();
		if (!store?.nextCursor || loadingOlderMain() || isDisconnected()) return;
		loadingOlderMain.set(true);
		error.set(null);
		try {
			const page = await rpc.list_messages(PAGE_SIZE, store.nextCursor);
			const latest = mainMessages();
			if (latest) mainMessages.mutate(latest.prependPage(page));
		} catch (err) {
			error.set(formatError(err));
		} finally {
			loadingOlderMain.set(false);
		}
	};
	const loadOlderThread = async () => {
		const threadId = activeThreadId();
		const store = threadReplies();
		if (!threadId || !store?.nextCursor || loadingOlderThread() || isDisconnected()) return;
		loadingOlderThread.set(true);
		error.set(null);
		try {
			const page = await rpc.list_thread(threadId, PAGE_SIZE, store.nextCursor);
			const latest = threadReplies();
			if (latest && activeThreadId() === threadId) threadReplies.mutate(latest.prependPage(page));
		} catch (err) {
			error.set(formatError(err));
		} finally {
			loadingOlderThread.set(false);
		}
	};
	const sendMessage = async (body, mentionIds) => {
		error.set(null);
		try {
			const created = await rpc.send_message(body, mentionIds);
			const store = mainMessages();
			if (store) mainMessages.mutate(store.upsert(created));
			mainListRef?.scrollToEnd({ animated: true });
			if (created.subscribed_agent_ids.length > 0) activeThreadId.set(created.id);
		} catch (err) {
			error.set(formatError(err));
			throw err;
		}
	};
	const sendReply = async (body, mentionIds) => {
		const threadId = activeThreadId();
		if (!threadId) return;
		error.set(null);
		try {
			const created = await rpc.reply(threadId, body, mentionIds);
			const store = threadReplies();
			if (store && activeThreadId() === threadId) threadReplies.mutate(store.upsert(created));
		} catch (err) {
			error.set(formatError(err));
			throw err;
		}
	};
	const editMessage = async (message, nextBody) => {
		error.set(null);
		try {
			const updated = await rpc.edit_message(message.id, nextBody, message.thread_id ?? void 0);
			if (message.thread_id) {
				const store = threadReplies();
				if (store && activeThreadId() === message.thread_id) threadReplies.mutate(store.upsert(updated));
			} else {
				const store = mainMessages();
				if (store) mainMessages.mutate(store.upsert(updated));
			}
		} catch (err) {
			error.set(formatError(err));
			throw err;
		}
	};
	const deleteMessage = async (message) => {
		error.set(null);
		try {
			await rpc.delete_message(message.id, message.thread_id ?? void 0);
			if (message.thread_id) {
				const store = threadReplies();
				if (store && activeThreadId() === message.thread_id) threadReplies.mutate(store.remove(message.id));
			} else {
				const store = mainMessages();
				if (store) mainMessages.mutate(store.remove(message.id));
				if (activeThreadId() === message.id) activeThreadId.set(null);
			}
		} catch (err) {
			error.set(formatError(err));
		}
	};
	const toggleReaction = async (message, emoji) => {
		error.set(null);
		try {
			const updated = await rpc.toggle_reaction(message.id, emoji, message.thread_id ?? void 0);
			if (message.thread_id) {
				const store = threadReplies();
				if (store && activeThreadId() === message.thread_id) threadReplies.mutate(store.upsert(updated));
			} else {
				const store = mainMessages();
				if (store) mainMessages.mutate(store.upsert(updated));
			}
		} catch (err) {
			error.set(formatError(err));
		}
	};
	const showInitialLoading = computed(() => !mainMessages() && (mainMessages.loading() || isDisconnected()));
	const hasActiveThread = computed(() => activeParent() !== null);
	const threadRepliesReady = computed(() => threadReplies() !== void 0 && !threadReplies.loading());
	const currentUserId = () => currentUser()?.id ?? null;
	const mainPane = (() => {
		const __nsh_hv4 = element("view");
		prop(__nsh_hv4, "class", "flex-1 min-w-0 bg-card");
		insert(__nsh_hv4, [
			() => isDisconnected() && (() => {
				const __nsh_hv5 = element("view");
				prop(__nsh_hv5, "class", "px-5 pt-3");
				insert(__nsh_hv5, component(Alert, {
					variant: "warning",
					icon: "triangle-alert",
					get children() {
						return component(AlertDescription, { get children() {
							return "Disconnected — waiting to reconnect...";
						} });
					}
				}));
				return __nsh_hv5;
			})(),
			() => error() !== null && (() => {
				const __nsh_hv6 = element("view");
				prop(__nsh_hv6, "class", "px-5 pt-3");
				insert(__nsh_hv6, component(Alert, {
					variant: "destructive",
					icon: "octagon-x",
					get children() {
						return component(AlertDescription, { get children() {
							return error();
						} });
					}
				}));
				return __nsh_hv6;
			})(),
			() => mainMessages.error() !== void 0 && (() => {
				const __nsh_hv7 = element("view");
				prop(__nsh_hv7, "class", "px-5 pt-3");
				insert(__nsh_hv7, component(Alert, {
					variant: "destructive",
					icon: "octagon-x",
					get children() {
						return component(AlertDescription, { get children() {
							return ["Couldn’t load messages: ", () => formatError(mainMessages.error())];
						} });
					}
				}));
				return __nsh_hv7;
			})(),
			() => showInitialLoading() ? component(ChatSkeleton, {}) : component(list, {
				ref: (node) => {
					mainListRef = node;
				},
				get each() {
					return mainRows();
				},
				keyExtractor: (row) => row.key,
				estimatedItemSize: 76,
				initialScrollAtEnd: true,
				maintainVisibleContentPosition: {
					autoscrollToBottomThreshold: 80,
					animated: true
				},
				onLoadMoreAtStart: () => void loadOlderMain(),
				loadMoreAtStartThreshold: .5,
				class: "flex-1",
				contentClass: "py-3",
				get header() {
					return loadingOlderMain() ? (() => {
						const __nsh_hv8 = element("view");
						prop(__nsh_hv8, "class", "flex-row items-center justify-center gap-2 py-2.5");
						const __nsh_hv9 = clone(__nsh_ht0);
						append(__nsh_hv8, __nsh_hv9);
						insert(__nsh_hv8, component(Spinner, { size: "xs" }), __nsh_hv9);
						return __nsh_hv8;
					})() : void 0;
				},
				get empty() {
					return component(Empty, {
						class: "flex-1",
						get children() {
							return component(EmptyHeader, { get children() {
								return [
									component(EmptyMedia, {
										variant: "icon",
										get children() {
											return component(ChatIcon, {
												name: "messageSquare",
												size: 20,
												class: "tint-muted-foreground"
											});
										}
									}),
									component(EmptyTitle, { get children() {
										return "Start the conversation";
									} }),
									component(EmptyDescription, { get children() {
										return "Send a message below or @mention an agent to collaborate in a thread.";
									} })
								];
							} });
						}
					});
				},
				get children() {
					return (row) => row().kind === "date" ? (() => {
						const __nsh_hv10 = element("view");
						prop(__nsh_hv10, "class", "flex-row items-center gap-3 px-5 py-3");
						const __nsh_hv11 = element("view");
						prop(__nsh_hv11, "class", "rounded-full border border-border bg-card px-3 py-0.5");
						const __nsh_hv12 = element("text");
						prop(__nsh_hv12, "class", "text-xs font-medium text-muted-foreground");
						insert(__nsh_hv12, () => row().label);
						append(__nsh_hv11, __nsh_hv12);
						append(__nsh_hv10, __nsh_hv11);
						insert(__nsh_hv10, component(Separator, { class: "flex-1" }), __nsh_hv11);
						insert(__nsh_hv10, component(Separator, { class: "flex-1" }));
						return __nsh_hv10;
					})() : component(MessageRow, {
						get message() {
							return row().message;
						},
						get grouped() {
							return row().grouped;
						},
						get users() {
							return users();
						},
						get currentUserId() {
							return currentUserId();
						},
						get disabled() {
							return isDisconnected();
						},
						get agentStatuses() {
							return agentStatuses()?.activeForThread(row().message.id) ?? [];
						},
						onOpenThread: (msg) => activeThreadId.set(msg.id),
						onEdit: editMessage,
						onDelete: deleteMessage,
						onToggleReaction: toggleReaction
					});
				}
			}),
			component(Composer, {
				placeholder: "Message channel",
				get disabled() {
					return isDisconnected();
				},
				get currentUserId() {
					return currentUserId();
				},
				listUsers,
				onSend: sendMessage
			})
		]);
		return __nsh_hv4;
	})();
	const threadNode = () => component(ThreadPanel, {
		get parent() {
			return activeParent();
		},
		get replies() {
			return orderedReplies();
		},
		get repliesLoaded() {
			return threadRepliesReady();
		},
		get loadingOlder() {
			return loadingOlderThread();
		},
		get agentStatuses() {
			return agentStatuses()?.activeForThread(activeParent().id) ?? [];
		},
		get users() {
			return users();
		},
		get currentUserId() {
			return currentUserId();
		},
		get disabled() {
			return isDisconnected();
		},
		get compact() {
			return compact();
		},
		listUsers,
		onClose: () => activeThreadId.set(null),
		onLoadOlder: loadOlderThread,
		onReply: sendReply,
		onEdit: editMessage,
		onDelete: deleteMessage,
		onToggleReaction: toggleReaction
	});
	return (() => {
		const __nsh_hv13 = element("view");
		prop(__nsh_hv13, "class", "flex-1 bg-card");
		insert(__nsh_hv13, [
			() => showTabBar() && (() => {
				const __nsh_hv14 = element("view");
				prop(__nsh_hv14, "class", "h-11 flex-row items-center gap-1 px-4 border-b border-border bg-card");
				insert(__nsh_hv14, [component(Tabs, {
					get value() {
						return activeTabId();
					},
					onChange: ({ value }) => activeTabId.set(value),
					class: "shrink min-w-0 h-full justify-end",
					get children() {
						return component(TabsList, {
							variant: "line",
							size: "md",
							class: "border-b-0 gap-0.5 h-full items-center",
							get children() {
								return [component(TabsTrigger, {
									value: MESSAGES_TAB_ID,
									textValue: "Messages",
									class: "h-full px-3 gap-2",
									get children() {
										return [component(ChatIcon, {
											name: "messageSquare",
											size: 15,
											get class() {
												return activeTabId() === MESSAGES_TAB_ID ? "tint-foreground" : "tint-foreground/65";
											}
										}), (() => {
											const __nsh_hv15 = element("text");
											bindProp(__nsh_hv15, "class", () => `text-sm ${activeTabId() === MESSAGES_TAB_ID ? "font-semibold text-foreground" : "text-muted-foreground"}`);
											const __nsh_hv16 = text("Messages");
											append(__nsh_hv15, __nsh_hv16);
											return __nsh_hv15;
										})()];
									}
								}), () => tabs().map((tab) => {
									const selected = activeTabId() === tab.plugin.instance_id;
									return component(TabsTrigger, {
										get value() {
											return tab.plugin.instance_id;
										},
										get textValue() {
											return tab.name;
										},
										class: "group h-full pl-3 pr-2 gap-2",
										onClose: () => void deleteTab(tab),
										get children() {
											return [
												component(Icon, {
													get name() {
														return resolveTabIcon(tab.icon);
													},
													size: "sm",
													class: selected ? "text-foreground" : "text-foreground/65"
												}),
												(() => {
													const __nsh_hv17 = element("text");
													prop(__nsh_hv17, "class", `text-sm ${selected ? "font-semibold text-foreground" : "text-muted-foreground"}`);
													insert(__nsh_hv17, () => tab.name);
													return __nsh_hv17;
												})(),
												component(TabsClose, {
													class: "opacity-0 group-hover:opacity-100 transition-opacity -mr-1",
													get accessibilityLabel() {
														return `Close ${tab.name}`;
													}
												})
											];
										}
									});
								})];
							}
						});
					}
				}), () => allowedTabPlugins().length > 0 && component(Button, {
					variant: "outline",
					size: "xs",
					icon: "plus",
					iconOnly: true,
					get disabled() {
						return tabBusy() || isDisconnected();
					},
					onPress: openAddTabDialog,
					tooltip: "Add tab",
					accessibilityLabel: "Add tab",
					class: "ml-1 size-7 rounded-md text-muted-foreground hover:text-foreground"
				})]);
				return __nsh_hv14;
			})(),
			() => activeTab() ? component(PluginSurface, {
				get instanceId() {
					return activeTab().plugin.instance_id;
				},
				get name() {
					return activeTab().plugin.name;
				},
				get version() {
					return activeTab().plugin.version;
				},
				class: "flex-1"
			}) : !hasActiveThread() ? mainPane : compact() ? threadNode() : component(ResizablePanelGroup, {
				axis: "horizontal",
				class: "flex-1",
				get children() {
					return [component(ResizablePanel, {
						minSize: 320,
						get children() {
							return mainPane;
						}
					}), component(ResizablePanel, {
						get preferredSize() {
							return threadWidth();
						},
						minSize: 320,
						maxSize: 640,
						fixed: true,
						onResize: ({ size }) => threadWidth.set(size),
						get children() {
							return threadNode();
						}
					})];
				}
			}),
			component(AddTabDialog, {
				open: addTabOpen,
				onOpenChange: (open) => addTabOpen.set(open),
				allowed: allowedTabPlugins,
				busy: tabBusy,
				disabled: isDisconnected,
				error,
				onAdd: createTab
			})
		]);
		return __nsh_hv13;
	})();
}
mount(() => component(CanopyProvider, { get children() {
	return component(App, {});
} }));

//#endregion