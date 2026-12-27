import { effect, signal, Text, View } from "nsh";
import {
  Alert,
  AlertDescription,
  Badge,
  Button,
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Field,
  FieldDescription,
  FieldGroup,
  FieldLabel,
  Input,
  ScrollArea,
  Select,
  Switch,
  Textarea,
} from "nsh-longbridge";
import type { JsonSchema } from "@canopy-oss/plugin-sdk/server";
import type { AllowedTabDescriptor } from "../service";

interface SchemaField {
  key: string;
  label: string;
  schema: JsonSchema;
  required: boolean;
}

export interface PluginPickerSubmission {
  name: string;
  caption: string;
  plugin: AllowedTabDescriptor;
  userConfig: Record<string, unknown>;
}

export interface PluginPickerDialogProps {
  mode: "tab" | "message";
  open: () => boolean;
  onOpenChange: (open: boolean) => void;
  allowed: () => readonly AllowedTabDescriptor[];
  busy: () => boolean;
  disabled: () => boolean;
  error: () => string | null;
  initialCaption?: () => string;
  onSubmit: (submission: PluginPickerSubmission) => Promise<void>;
}

function humanizeKey(key: string): string {
  return key
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (ch) => ch.toUpperCase());
}

function editableFieldsForPlugin(plugin: AllowedTabDescriptor | null): SchemaField[] {
  const schema = plugin?.config_schema;

  if (!schema || schema.type !== "object" || !schema.properties) {
    return [];
  }

  const requiredSet = new Set(schema.required ?? []);
  const fields: SchemaField[] = [];

  for (const [key, propSchema] of Object.entries(schema.properties)) {
    if (
      propSchema.type !== "string" &&
      propSchema.type !== "number" &&
      propSchema.type !== "integer" &&
      propSchema.type !== "boolean"
    ) {
      continue;
    }

    fields.push({
      key,
      label: humanizeKey(key),
      schema: propSchema,
      required: requiredSet.has(key),
    });
  }

  return fields;
}

export function PluginPickerDialog(props: PluginPickerDialogProps) {
  const step = signal<1 | 2>(1);
  const name = signal("");
  const caption = signal("");
  const selectedPluginKey = signal<string>("0");
  const configValues = signal<Record<string, unknown>>({});

  effect(() => {
    if (props.open()) {
      step.set(1);
      name.set("");
      caption.set(props.initialCaption ? props.initialCaption() : "");
      selectedPluginKey.set("0");
      configValues.set({});
    }
  });

  const isTabMode = () => props.mode === "tab";

  const selectedPlugin = (): AllowedTabDescriptor | null => {
    const plugins = props.allowed();

    if (plugins.length === 0) {
      return null;
    }

    const idx = Number.parseInt(selectedPluginKey(), 10);

    return plugins[Number.isFinite(idx) && idx >= 0 && idx < plugins.length ? idx : 0] ?? null;
  };

  const fields = () => editableFieldsForPlugin(selectedPlugin());
  const hasConfigStep = () => fields().length > 0;

  const setFieldValue = (key: string, value: unknown) => {
    configValues.set({ ...configValues(), [key]: value });
  };

  const buildUserConfig = (): { valid: boolean; config: Record<string, unknown> } => {
    const out: Record<string, unknown> = {};
    const values = configValues();

    for (const f of fields()) {
      const raw = values[f.key];

      if (f.schema.type === "boolean") {
        if (typeof raw === "boolean") {
          out[f.key] = raw;
        } else if (f.required) {
          out[f.key] = false;
        }
        continue;
      }

      if (f.schema.type === "number" || f.schema.type === "integer") {
        const str = typeof raw === "string" ? raw.trim() : "";

        if (str.length === 0) {
          if (f.required) {
            return { valid: false, config: {} };
          }
          continue;
        }

        const parsed = f.schema.type === "integer" ? Number.parseInt(str, 10) : Number(str);

        if (!Number.isFinite(parsed)) {
          return { valid: false, config: {} };
        }

        out[f.key] = parsed;
        continue;
      }

      const str = typeof raw === "string" ? raw.trim() : "";

      if (str.length === 0) {
        if (f.required) {
          return { valid: false, config: {} };
        }
        continue;
      }

      out[f.key] = str;
    }

    return { valid: true, config: out };
  };

  const step1Valid = () => {
    if (selectedPlugin() === null || props.busy() || props.disabled()) {
      return false;
    }

    return isTabMode() ? Boolean(name().trim()) : true;
  };

  const canSubmit = () => step1Valid() && buildUserConfig().valid;

  const submit = async () => {
    const plugin = selectedPlugin();
    const { valid, config } = buildUserConfig();
    const trimmedName = name().trim();

    if (!plugin || !valid || (isTabMode() && !trimmedName) || props.busy() || props.disabled()) {
      return;
    }

    await props.onSubmit({
      name: trimmedName,
      caption: caption().trim(),
      plugin,
      userConfig: config,
    });
  };

  const handlePrimaryAction = () => {
    if (step() === 1 && hasConfigStep()) {
      if (step1Valid()) {
        step.set(2);
      }
      return;
    }

    void submit();
  };

  const pluginItems = () =>
    props.allowed().map((plugin, idx) => ({
      value: String(idx),
      title: plugin.label ? `${plugin.label} (${plugin.name})` : `${plugin.name} v${plugin.version}`,
    }));

  const defaultMessageTitle = () =>
    selectedPlugin()?.label ?? selectedPlugin()?.name ?? "Optional title";

  return (
    <Dialog open={props.open()} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="max-w-lg w-full p-0 gap-0 overflow-hidden">
        <DialogHeader class="px-6 pt-5 pb-4 border-b border-border bg-card/40">
          <View class="flex-row items-center justify-between gap-2 pr-8">
            <DialogTitle>
              {step() === 1
                ? isTabMode()
                  ? "Add tab"
                  : "Send plugin"
                : `Configure ${selectedPlugin()?.label ?? selectedPlugin()?.name ?? "plugin"}`}
            </DialogTitle>
            {hasConfigStep() && <Badge variant="outline">Step {step()} of 2</Badge>}
          </View>
          {step() === 2 && (
            <DialogDescription>
              {isTabMode()
                ? "Fill in the configuration options for this tab."
                : "Fill in the configuration options for this inline plugin."}
            </DialogDescription>
          )}
        </DialogHeader>

        <ScrollArea class="max-h-[60vh]">
          {step() === 1 ? (
            <View class="px-6 py-5 gap-5">
              <View class="gap-4">
                {isTabMode() && (
                  <View class="gap-1.5">
                    <Text class="text-sm font-medium text-foreground">Tab name</Text>
                    <Input
                      value={name()}
                      disabled={props.busy() || props.disabled()}
                      onChange={({ value }) => name.set(value)}
                      onSubmit={handlePrimaryAction}
                      placeholder="e.g. Sprint Tasks"
                      accessibilityLabel="Tab name"
                    />
                  </View>
                )}

                <View class="gap-1.5">
                  <Text class="text-sm font-medium text-foreground">Plugin type</Text>
                  <Select
                    items={pluginItems()}
                    value={selectedPluginKey()}
                    disabled={props.busy() || props.disabled() || props.allowed().length === 0}
                    onChange={({ value }) => {
                      if (value !== null) {
                        selectedPluginKey.set(value);
                        configValues.set({});
                      }
                    }}
                    placeholder="Select plugin type"
                    accessibilityLabel="Plugin type"
                    class="w-full"
                  />
                  {selectedPlugin()?.description && (
                    <Text class="text-xs text-muted-foreground">
                      {selectedPlugin()!.description}
                    </Text>
                  )}
                </View>

                {!isTabMode() && (
                  <>
                    <View class="gap-1.5">
                      <Text class="text-sm font-medium text-foreground">Title (optional)</Text>
                      <Input
                        value={name()}
                        disabled={props.busy() || props.disabled()}
                        onChange={({ value }) => name.set(value)}
                        onSubmit={handlePrimaryAction}
                        placeholder={defaultMessageTitle()}
                        accessibilityLabel="Plugin title"
                      />
                    </View>

                    <View class="gap-1.5">
                      <Text class="text-sm font-medium text-foreground">Caption (optional)</Text>
                      <Textarea
                        value={caption()}
                        size="sm"
                        disabled={props.busy() || props.disabled()}
                        onChange={({ value }) => caption.set(value)}
                        placeholder="Add context or @mentions above this plugin..."
                        accessibilityLabel="Message caption"
                        class="max-h-32"
                      />
                    </View>
                  </>
                )}
              </View>

              {props.error() !== null && (
                <Alert variant="destructive" icon="octagon-x">
                  <AlertDescription>{props.error()}</AlertDescription>
                </Alert>
              )}
            </View>
          ) : (
            <View class="px-6 py-5 gap-5">
              <FieldGroup>
                {fields().map((f) => {
                  const val = configValues()[f.key];

                  if (f.schema.type === "boolean") {
                    return (
                      <View class="flex-row items-center justify-between gap-3 py-1">
                        <View class="flex-1 min-w-0 gap-0.5">
                          <Text class="text-sm font-medium text-foreground">
                            {f.label}
                            {f.required ? " *" : ""}
                          </Text>
                          {f.schema.description && (
                            <Text class="text-xs text-muted-foreground">
                              {f.schema.description}
                            </Text>
                          )}
                        </View>
                        <Switch
                          checked={Boolean(val)}
                          disabled={props.busy() || props.disabled()}
                          onChange={({ checked }) => setFieldValue(f.key, checked)}
                          accessibilityLabel={f.label}
                        />
                      </View>
                    );
                  }

                  if (f.schema.type === "string" && f.schema.enum && f.schema.enum.length > 0) {
                    const enumItems = f.schema.enum.map((opt) => ({
                      value: String(opt),
                      title: String(opt),
                    }));

                    return (
                      <Field>
                        <FieldLabel>
                          {f.label}
                          {f.required ? " *" : ""}
                        </FieldLabel>
                        <Select
                          items={enumItems}
                          value={typeof val === "string" ? val : null}
                          disabled={props.busy() || props.disabled()}
                          onChange={({ value }) => setFieldValue(f.key, value ?? "")}
                          placeholder={`Select ${f.label.toLowerCase()}`}
                          accessibilityLabel={f.label}
                        />
                        {f.schema.description && (
                          <FieldDescription>{f.schema.description}</FieldDescription>
                        )}
                      </Field>
                    );
                  }

                  return (
                    <Field>
                      <FieldLabel>
                        {f.label}
                        {f.required ? " *" : ""}
                      </FieldLabel>
                      <Input
                        value={typeof val === "string" ? val : ""}
                        disabled={props.busy() || props.disabled()}
                        onChange={({ value }) => setFieldValue(f.key, value)}
                        placeholder={
                          f.schema.type === "integer" || f.schema.type === "number"
                            ? "Enter a number"
                            : `Enter ${f.label.toLowerCase()}`
                        }
                        accessibilityLabel={f.label}
                      />
                      {f.schema.description && (
                        <FieldDescription>{f.schema.description}</FieldDescription>
                      )}
                    </Field>
                  );
                })}
              </FieldGroup>

              {props.error() !== null && (
                <Alert variant="destructive" icon="octagon-x">
                  <AlertDescription>{props.error()}</AlertDescription>
                </Alert>
              )}
            </View>
          )}
        </ScrollArea>

        <DialogFooter class="px-6 py-4 border-t border-border bg-card/40">
          {step() === 2 ? (
            <Button variant="outline" disabled={props.busy()} onPress={() => step.set(1)}>
              Back
            </Button>
          ) : (
            <DialogClose>Cancel</DialogClose>
          )}

          {step() === 1 && hasConfigStep() ? (
            <Button iconEnd="arrow-right" disabled={!step1Valid()} onPress={handlePrimaryAction}>
              Next
            </Button>
          ) : (
            <Button loading={props.busy()} disabled={!canSubmit()} onPress={() => void submit()}>
              {isTabMode()
                ? props.busy()
                  ? "Adding..."
                  : "Add tab"
                : props.busy()
                  ? "Sending..."
                  : "Send plugin"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
