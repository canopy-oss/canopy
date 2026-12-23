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
  clientName?: string | null;
  clientHost?: string | null;
  redirectHost?: string | null;
  redirectIsLoopback?: boolean;
  tenantSlug?: string | null;
  userDisplayName?: string | null;
  userEmail?: string | null;
  scopes?: string[];
  error?: string | null;
  busy: () => boolean;
  onDecide: (approved: boolean) => void;
}) {
  const hasTransaction = Boolean(props.clientName);

  return (
    <View class="flex-1 items-center justify-center p-6">
      <Card class="w-96">
        <CardHeader>
          <View class="flex-row items-center gap-2.5">
            <View
              class={`w-3 h-3 rounded-full ${hasTransaction ? "bg-primary" : "bg-destructive"}`}
            />
            <CardTitle>
              {hasTransaction
                ? `Authorize ${props.clientName}`
                : "Authorization unavailable"}
            </CardTitle>
          </View>
          <CardDescription>
            {hasTransaction
              ? "This application is requesting access to your Canopy workspace."
              : "This authorization request could not be verified."}
          </CardDescription>
        </CardHeader>

        <CardContent class="gap-3">
          {hasTransaction && (props.tenantSlug || props.userDisplayName || props.userEmail) && (
            <View class="bg-muted border border-border rounded-lg p-3 gap-1">
              <Text class="text-xs font-medium text-muted-foreground">Account</Text>
              {props.tenantSlug && (
                <Text class="text-sm font-medium text-foreground">
                  Tenant: {props.tenantSlug}
                </Text>
              )}
              {(props.userDisplayName || props.userEmail) && (
                <Text class="text-xs text-muted-foreground">
                  {[props.userDisplayName, props.userEmail].filter(Boolean).join(" · ")}
                </Text>
              )}
            </View>
          )}

          {hasTransaction && (props.clientHost || props.redirectHost) && (
            <View class="bg-muted border border-border rounded-lg p-3 gap-1">
              <Text class="text-xs font-medium text-muted-foreground">Application</Text>
              {props.clientHost && (
                <Text class="text-xs text-foreground">Origin: {props.clientHost}</Text>
              )}
              {props.redirectHost && (
                <Text class="text-xs text-muted-foreground">
                  Redirect: {props.redirectHost}
                  {props.redirectIsLoopback ? " (loopback)" : ""}
                </Text>
              )}
            </View>
          )}

          {hasTransaction && (
            <View class="bg-muted border border-border rounded-lg p-3 gap-1">
              <Text class="text-xs font-medium text-muted-foreground">Requested scopes</Text>
              <Text class="text-sm text-foreground">
                {(props.scopes ?? []).join(", ") || "default"}
              </Text>
            </View>
          )}

          {props.error && (
            <Alert variant="destructive" icon="octagon-x">
              <AlertDescription>{props.error}</AlertDescription>
            </Alert>
          )}
        </CardContent>

        {hasTransaction && (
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
        )}
      </Card>
    </View>
  );
}
