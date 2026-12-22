import { Text, View } from "nsh";
import {
  Alert,
  AlertDescription,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "nsh-longbridge";

export function ConsentScreen(props: {
  clientName?: string;
  scopes?: string[];
  error?: string | null;
  busy: () => boolean;
  onDecide: (approved: boolean) => void;
}) {
  return (
    <View class="flex-1 items-center justify-center p-6">
      <Card class="w-96">
        <CardHeader>
          <View class="flex-row items-center gap-2.5">
            <View class="w-3 h-3 rounded-full bg-primary" />
            <CardTitle>Authorize {props.clientName ?? "Client"}</CardTitle>
          </View>
          <CardDescription>
            This application is requesting access to your Canopy workspace.
          </CardDescription>
        </CardHeader>

        <CardContent class="gap-4">
          <View class="bg-muted border border-border rounded-lg p-3 gap-1">
            <Text class="text-xs font-medium text-muted-foreground">Requested scopes</Text>
            <Text class="text-sm text-foreground">
              {(props.scopes ?? []).join(", ") || "default"}
            </Text>
          </View>

          {props.error && (
            <Alert variant="destructive" icon="octagon-x">
              <AlertDescription>{props.error}</AlertDescription>
            </Alert>
          )}
        </CardContent>

        <CardFooter class="gap-3">
          <Button
            class="flex-1"
            loading={props.busy()}
            onPress={() => props.onDecide(true)}
          >
            Approve
          </Button>
          <Button
            class="flex-1"
            variant="outline"
            disabled={props.busy()}
            onPress={() => props.onDecide(false)}
          >
            Deny
          </Button>
        </CardFooter>
      </Card>
    </View>
  );
}
