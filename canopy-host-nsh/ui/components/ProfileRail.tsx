import { Text, View } from "nsh";
import { Button, Separator } from "nsh-longbridge";
import type { ProfileSummary } from "../types";

function profileInitials(profile: ProfileSummary): string {
  const source = (profile.label || profile.name).trim();
  const parts = source.split(/[\s\-_]+/).filter(Boolean);

  if (parts.length >= 2) {
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }

  return source.slice(0, 2).toUpperCase() || "?";
}

export function ProfileRail(props: {
  profiles: () => ProfileSummary[];
  selected: () => string | null | undefined;
  onSelect: (name: string) => void;
  onAdd: () => void;
}) {
  return (
    <View class="w-16 bg-card border-r border-border py-3 items-center gap-2.5">
      {props.profiles().map((profile) => {
        const isSelected = props.selected() === profile.name;
        const needsAuth = profile.status === "signed-out";

        return (
          <View class="relative">
            <Button
              size="sm"
              variant={isSelected ? "default" : "secondary"}
              selected={isSelected}
              class="w-10 h-10 rounded-full px-0"
              accessibilityLabel={`${profile.label} (${profile.server})`}
              onPress={() => props.onSelect(profile.name)}
            >
              {profileInitials(profile)}
            </Button>

            {needsAuth && (
              <View class="absolute -top-0.5 -right-0.5 w-3.5 h-3.5 rounded-full bg-destructive items-center justify-center border border-card">
                <Text class="text-xs font-bold text-destructive-foreground">!</Text>
              </View>
            )}
          </View>
        );
      })}

      <Separator class="w-8 my-1" />

      <Button
        size="sm"
        variant={props.selected() === null ? "default" : "outline"}
        class="w-10 h-10 rounded-full px-0"
        icon="plus"
        accessibilityLabel="Add profile"
        onPress={props.onAdd}
      />
    </View>
  );
}
