import { Text, View } from "nsh";
import { Card, CardContent, Spinner } from "nsh-longbridge";

export function LoadingScreen() {
  return (
    <View class="flex-1 items-center justify-center p-6">
      <Card class="py-4">
        <CardContent class="flex-row items-center gap-3">
          <Spinner size="sm" />
          <Text class="text-sm font-medium text-foreground">Loading Canopy...</Text>
        </CardContent>
      </Card>
    </View>
  );
}
