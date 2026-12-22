import { List, mount, resource, signal, View } from "nsh";

import {
  Alert,
  AlertDescription,
  Badge,
  Button,
  Card,
  CardAction,
  CardContent,
  CardHeader,
  CardTitle,
  Checkbox,
  DescriptionDetails,
  DescriptionItem,
  DescriptionList,
  DescriptionTerm,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Icon,
  Input,
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemTitle,
  Spinner,
} from "nsh-longbridge";

import { CanopyProvider, useCanopy } from "@canopy/plugin-sdk/client";

import type TodoService from "./service";
import type { Todo } from "./service";
import { formatError, isNotFoundError, TodoList } from "./todo";

function App() {
  const { rpc, linkState, onEvent } = useCanopy<TodoService>();
  const title = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);

  const tasks = resource(
    () => (linkState() === "connected" ? true : null),
    async () => TodoList.fromItems(await rpc.list()),
  );

  onEvent((event) => {
    const list = tasks();

    if (list) {
      tasks.mutate(list.applyEvent(event));
    }
  });

  const addTask = async () => {
    const trimmed = title().trim();

    if (!trimmed || busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      await rpc.create(trimmed);
      title.set("");
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const toggleTask = async (todo: Todo) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      await rpc.complete(todo.id, !todo.completed);
    } catch (err: unknown) {
      if (isNotFoundError(err)) {
        const list = tasks();

        if (list) {
          tasks.mutate(list.remove(todo.id));
        }
      }

      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const selectTask = async (todo: Todo) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    error.set(null);

    try {
      const fetched = await rpc.get(todo.id);
      const list = tasks();

      if (list) {
        tasks.mutate(list.select(fetched));
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    }
  };

  const deleteTask = async (todo: Todo) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      await rpc.delete(todo.id);
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const items = () => tasks()?.ordered() ?? [];
  const selected = () => tasks()?.selected() ?? null;
  const completedCount = () => items().filter((item) => item.completed).length;
  const isDisconnected = () => linkState() !== "connected";

  return (
    <View class="flex-1 bg-background p-6 gap-4">
      <Item class="p-0">
        <ItemContent>
          <ItemTitle>
            Tasks
            <Badge variant="secondary">
              {completedCount()}/{items().length} done
            </Badge>
            {isDisconnected() && <Badge variant="outline">Disconnected</Badge>}
          </ItemTitle>
          <ItemDescription>canopy/todo</ItemDescription>
        </ItemContent>
      </Item>

      <InputGroup>
        <Input
          value={title()}
          disabled={busy() || isDisconnected()}
          onChange={({ value }) => title.set(value)}
          onSubmit={() => void addTask()}
          placeholder="Add a new task..."
          accessibilityLabel="New task title"
        />
        <InputGroupAddon align="inlineEnd">
          <InputGroupButton
            variant="default"
            icon="plus"
            disabled={!title().trim() || busy() || isDisconnected()}
            onPress={() => void addTask()}
          >
            Add task
          </InputGroupButton>
        </InputGroupAddon>
      </InputGroup>

      {error() !== null && (
        <Alert variant="destructive" icon="octagon-x">
          <AlertDescription>{error()}</AlertDescription>
        </Alert>
      )}

      {tasks.error() !== undefined && (
        <Alert variant="destructive" icon="octagon-x">
          <AlertDescription>Couldn’t load tasks: {formatError(tasks.error())}</AlertDescription>
        </Alert>
      )}

      {!tasks() && (tasks.loading() || isDisconnected()) && (
        <Empty>
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <Spinner />
            </EmptyMedia>
            <EmptyTitle>
              {isDisconnected() ? "Waiting for connection..." : "Loading tasks..."}
            </EmptyTitle>
          </EmptyHeader>
        </Empty>
      )}

      {tasks() !== undefined && tasks()!.isEmpty() && (
        <Empty class="border">
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <Icon name="circle-check" />
            </EmptyMedia>
            <EmptyTitle>All clear</EmptyTitle>
            <EmptyDescription>Add your first task above to get started.</EmptyDescription>
          </EmptyHeader>
        </Empty>
      )}

      <List
        each={items()}
        keyExtractor={(item) => item.id}
        estimatedItemSize={54}
        class="flex-1"
      >
        {(todo) => (
          <Item variant="outline" size="sm" class="mb-2">
            <ItemContent>
              <Checkbox
                checked={todo().completed}
                disabled={busy() || isDisconnected()}
                onChange={() => void toggleTask(todo())}
                labelClass={todo().completed ? "line-through text-muted-foreground" : ""}
              >
                {todo().title}
              </Checkbox>
            </ItemContent>

            <ItemActions>
              <Badge variant="outline">r{todo().revision}</Badge>
              <Button
                variant="ghost"
                size="xs"
                disabled={busy() || isDisconnected()}
                onPress={() => void selectTask(todo())}
              >
                Details
              </Button>
              <Button
                variant="ghost"
                size="xs"
                icon="trash-2"
                iconOnly
                disabled={busy() || isDisconnected()}
                onPress={() => void deleteTask(todo())}
                accessibilityLabel={`Delete ${todo().title}`}
              />
            </ItemActions>
          </Item>
        )}
      </List>

      {selected() !== null && (
        <Card>
          <CardHeader>
            <CardTitle>{selected()!.title}</CardTitle>
            <CardAction>
              <Button
                variant="ghost"
                size="xs"
                onPress={() => {
                  const list = tasks();

                  if (list) {
                    tasks.mutate(list.select(null));
                  }
                }}
              >
                Close
              </Button>
            </CardAction>
          </CardHeader>

          <CardContent>
            <DescriptionList orientation="horizontal" size="sm">
              <DescriptionItem>
                <DescriptionTerm>ID</DescriptionTerm>
                <DescriptionDetails>{selected()!.id}</DescriptionDetails>
              </DescriptionItem>
              <DescriptionItem>
                <DescriptionTerm>Revision</DescriptionTerm>
                <DescriptionDetails>{String(selected()!.revision)}</DescriptionDetails>
              </DescriptionItem>
              <DescriptionItem>
                <DescriptionTerm>Created</DescriptionTerm>
                <DescriptionDetails>{selected()!.created_at}</DescriptionDetails>
              </DescriptionItem>
              <DescriptionItem>
                <DescriptionTerm>Updated</DescriptionTerm>
                <DescriptionDetails>{selected()!.updated_at ?? "—"}</DescriptionDetails>
              </DescriptionItem>
            </DescriptionList>
          </CardContent>
        </Card>
      )}
    </View>
  );
}

mount(() => (
  <CanopyProvider>
    <App />
  </CanopyProvider>
));
