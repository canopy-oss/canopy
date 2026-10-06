# Hello world RPC test shell

Run from this directory:

```sh
dx serve --web
```

Click **Test RPC Function** to send `{ data: "message sent!" }`. The default
handler in `index.html` echoes the request. Replace it with your test handler,
or assign one in the browser console:

```js
globalThis.canopyRpcHandler = async (request) => {
    return { data: `Custom response: ${request.data}` };
};
```

Handlers may return a response directly or a Promise. Return `{ data: string }`,
or throw/reject to exercise the error display. The handler is looked up on each
call, so it can be changed without rebuilding.

The `canopy-client-plugin` `web` feature adapts RPC calls to this JavaScript
handler for browser testing. Without that feature, the crate generates its WIT
component bindings, which need a component host rather than the browser's core
WebAssembly loader. Dioxus injects the JavaScript/Wasm bootstrap into `index.html`;
do not add a second bootstrap script.
