import { signal, Text, View } from "nsh";
import {
  Avatar,
  Badge,
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Dialog,
  DialogContent,
  DialogTitle,
  Icon,
  Input,
  ScrollArea,
  Separator,
} from "nsh-longbridge";
import type { ThemePatch } from "../host";
import type {
  ShellState,
  ThemeAppearanceMode,
  ThemeRadius,
} from "../types";

type SettingsSection = "look-and-feel" | "account";

const APPEARANCE_OPTIONS: {
  id: ThemeAppearanceMode;
  label: string;
  description: string;
}[] = [
  { id: "light", label: "Light", description: "Bright surfaces" },
  { id: "dark", label: "Dark", description: "Low-glare dark" },
  { id: "system", label: "System", description: "Match OS setting" },
];

const RADIUS_OPTIONS: {
  id: ThemeRadius;
  label: string;
  previewClass: string;
}[] = [
  { id: "sharp", label: "Sharp", previewClass: "rounded-sm" },
  { id: "default", label: "Default", previewClass: "rounded-md" },
  { id: "rounded", label: "Rounded", previewClass: "rounded-full" },
];

export function SettingsDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  state: () => ShellState;
  onUpdateTheme: (patch: ThemePatch) => void;
}) {
  const section = signal<SettingsSection>("look-and-feel");

  const currentProfile = () => {
    const selected = props.state().selectedProfile;

    if (!selected) {
      return null;
    }

    return props.state().profiles.find((p) => p.name === selected) ?? null;
  };

  return (
    <Dialog
      open={props.open}
      onOpenChange={({ open }) => props.onOpenChange(open)}
    >
      <DialogContent class="max-w-3xl w-full p-0 gap-0 overflow-hidden">
        <View class="flex-row items-center justify-between px-5 py-3.5 border-b border-border bg-card/60">
          <DialogTitle>Settings</DialogTitle>
        </View>

        <View class="flex-row h-[540px] bg-background">
          <View class="w-48 shrink-0 border-r border-border bg-card/40 p-2.5 gap-1">
            <Button
              variant={section() === "look-and-feel" ? "secondary" : "ghost"}
              selected={section() === "look-and-feel"}
              size="sm"
              icon="eye"
              onPress={() => section.set("look-and-feel")}
              class="justify-start"
            >
              Look & Feel
            </Button>

            <Button
              variant={section() === "account" ? "secondary" : "ghost"}
              selected={section() === "account"}
              size="sm"
              icon="user"
              onPress={() => section.set("account")}
              class="justify-start"
            >
              Account
            </Button>
          </View>

          <ScrollArea class="flex-1">
            {section() === "look-and-feel" ? (
              <View class="p-6 gap-6">
                <View class="gap-1">
                  <Text class="text-base font-semibold text-foreground">
                    Look & Feel
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    Customize appearance, color theme, and corner radius across Canopy and all mounted plugins.
                  </Text>
                </View>

                <View class="gap-2.5">
                  <View class="gap-0.5">
                    <Text class="text-sm font-medium text-foreground">
                      Color Mode
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      Choose light or dark mode, or follow your operating system.
                    </Text>
                  </View>

                  <View class="flex-row gap-2.5">
                    {APPEARANCE_OPTIONS.map((opt) => {
                      const active = props.state().themeAppearance === opt.id;

                      return (
                        <Button
                          variant={active ? "secondary" : "outline"}
                          selected={active}
                          onPress={() => props.onUpdateTheme({ appearance: opt.id })}
                          class={`flex-1 h-auto py-2.5 px-3 justify-start ${
                            active ? "border-primary" : ""
                          }`}
                        >
                          <View class="items-start gap-0.5">
                            <Text class="text-sm font-medium text-foreground">
                              {opt.label}
                            </Text>
                            <Text class="text-xs text-muted-foreground">
                              {opt.description}
                            </Text>
                          </View>
                        </Button>
                      );
                    })}
                  </View>
                </View>

                <Separator />

                <View class="gap-2.5">
                  <View class="gap-0.5">
                    <Text class="text-sm font-medium text-foreground">
                      Theme
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      Every theme includes paired light and dark palettes.
                    </Text>
                  </View>

                  <View class="flex-row flex-wrap gap-2.5">
                    {props.state().themes.map((theme) => {
                      const active = props.state().themeId === theme.id;
                      const previewBg =
                        props.state().themeAppearance === "light"
                          ? theme.lightBg
                          : theme.darkBg;

                      return (
                        <Button
                          variant={active ? "secondary" : "outline"}
                          selected={active}
                          onPress={() => props.onUpdateTheme({ name: theme.id })}
                          class={`w-[48%] h-auto py-2.5 px-3 justify-between ${
                            active ? "border-primary" : ""
                          }`}
                        >
                          <View class="flex-row items-center gap-3">
                            <View
                              class="w-7 h-7 rounded-full items-center justify-center border border-border"
                              style={{ backgroundColor: previewBg }}
                            >
                              <View
                                class="w-3.5 h-3.5 rounded-full"
                                style={{ backgroundColor: theme.swatch }}
                              />
                            </View>

                            <Text class="text-sm font-medium text-foreground">
                              {theme.name}
                            </Text>
                          </View>

                          {active && <Icon name="check" />}
                        </Button>
                      );
                    })}
                  </View>
                </View>

                <Separator />

                <View class="gap-2.5">
                  <View class="gap-0.5">
                    <Text class="text-sm font-medium text-foreground">
                      Corner Radius
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      Adjusts roundness across buttons, inputs, cards, and popovers.
                    </Text>
                  </View>

                  <View class="flex-row gap-2.5">
                    {RADIUS_OPTIONS.map((opt) => {
                      const active = props.state().themeRadius === opt.id;

                      return (
                        <Button
                          variant={active ? "secondary" : "outline"}
                          selected={active}
                          onPress={() => props.onUpdateTheme({ radius: opt.id })}
                          class={`flex-1 h-auto py-2.5 px-3 justify-start ${
                            active ? "border-primary" : ""
                          }`}
                        >
                          <View class="flex-row items-center gap-2.5">
                            <View
                              class={`w-4 h-4 border-2 border-primary ${opt.previewClass}`}
                            />
                            <Text class="text-sm font-medium text-foreground">
                              {opt.label}
                            </Text>
                          </View>
                        </Button>
                      );
                    })}
                  </View>
                </View>

                <Separator />

                <Card>
                  <CardHeader>
                    <CardTitle>Live Preview</CardTitle>
                  </CardHeader>
                  <CardContent class="gap-3">
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="flex-row items-center gap-2">
                        <Badge variant="default">Primary</Badge>
                        <Badge variant="secondary">Secondary</Badge>
                        <Badge variant="outline">Outline</Badge>
                      </View>

                      <View class="flex-row items-center gap-2">
                        <Button size="xs" variant="outline">
                          Cancel
                        </Button>
                        <Button size="xs">Save changes</Button>
                      </View>
                    </View>

                    <Input
                      value=""
                      readonly
                      placeholder="Preview input field with active theme tokens..."
                      accessibilityLabel="Theme preview input"
                    />
                  </CardContent>
                </Card>
              </View>
            ) : (
              <View class="p-6 gap-5">
                <View class="gap-1">
                  <Text class="text-base font-semibold text-foreground">
                    Account
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    Active profile and signed-in identity.
                  </Text>
                </View>

                {props.state().currentUser ? (
                  <Card>
                    <CardContent class="pt-4 gap-4">
                      <View class="flex-row items-center gap-3">
                        <Avatar
                          src={props.state().currentUser!.photoUrl}
                          name={props.state().currentUser!.displayName}
                          size="lg"
                        />
                        <View class="gap-0.5">
                          <Text class="text-sm font-semibold text-foreground">
                            {props.state().currentUser!.displayName}
                          </Text>
                          {props.state().currentUser!.email && (
                            <Text class="text-xs text-muted-foreground">
                              {props.state().currentUser!.email}
                            </Text>
                          )}
                        </View>
                      </View>

                      {currentProfile() && (
                        <View class="gap-1 pt-2 border-t border-border">
                          <Text class="text-xs text-muted-foreground">
                            Workspace: {currentProfile()!.label}
                          </Text>
                          {!props.state().fixedServer && (
                            <Text class="text-xs text-muted-foreground">
                              Server: {currentProfile()!.server}
                            </Text>
                          )}
                        </View>
                      )}
                    </CardContent>
                  </Card>
                ) : (
                  <Text class="text-sm text-muted-foreground">Not signed in.</Text>
                )}
              </View>
            )}
          </ScrollArea>
        </View>
      </DialogContent>
    </Dialog>
  );
}
