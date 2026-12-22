import { Text, View } from "nsh";
import { Button, Separator } from "nsh-longbridge";
import type { ShellState } from "../types";

function shortThemeName(name: string): string {
  return name.replace(/^Canopy\s+/i, "");
}

export function TopBar(props: {
  state: () => ShellState;
  busy: () => boolean;
  showSignOut?: boolean;
  onSelectTheme: (name: string) => void;
  onSignOut: () => void;
  class?: string;
}) {
  return (
    <View
      class={`flex-row items-center justify-between bg-card border-b border-border px-5 gap-4 ${props.class ?? ""}`}
    >
      <View class="flex-row items-center gap-2">
        <View class="w-2.5 h-2.5 rounded-full bg-primary" />
        <Text class="text-sm font-bold text-foreground">Canopy</Text>
      </View>

      <View class="flex-row items-center gap-3">
        <View class="flex-row items-center bg-muted border border-border rounded-lg p-0.5 gap-0.5">
          {props.state().themes.map((name) => (
            <Button
              size="xs"
              variant={props.state().themeName === name ? "secondary" : "ghost"}
              selected={props.state().themeName === name}
              onPress={() => props.onSelectTheme(name)}
            >
              {shortThemeName(name)}
            </Button>
          ))}
        </View>

        {props.state().userLabel && (
          <View class="flex-row items-center gap-3">
            <Separator orientation="vertical" class="h-4 self-center" />
            <Text class="text-xs font-medium text-muted-foreground">
              {props.state().userLabel}
            </Text>
          </View>
        )}

        {(props.showSignOut ?? true) && (
          <Button
            variant="outline"
            size="sm"
            icon="log-out"
            loading={props.busy()}
            onPress={props.onSignOut}
          >
            Sign out
          </Button>
        )}
      </View>
    </View>
  );
}
