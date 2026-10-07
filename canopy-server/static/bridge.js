(() => {
  const config = JSON.parse(document.getElementById('canopy-config').textContent);
  let port;
  const pending = new Map();
  const close = () => {
    for (const item of pending.values()) { clearTimeout(item.timer); item.reject(new Error('plugin frame closed')); }
    pending.clear();
    port?.close();
  };
  globalThis.canopyRpcHandler = ({data}) => {
    if (!port) return Promise.reject(new Error('host bridge is not connected'));
    if (typeof data !== 'string' || data.length > 65536) return Promise.reject(new Error('invalid RPC data'));
    if (pending.size >= 128) return Promise.reject(new Error('too many pending RPC requests'));
    return new Promise((resolve, reject) => {
      const id = crypto.randomUUID();
      const timer = setTimeout(() => {pending.delete(id); reject(new Error('RPC timed out'));}, 30000);
      pending.set(id, {resolve, reject, timer});
      port.postMessage({type: 'rpc', id, data});
    });
  };
  let failed = false;
  const fail = (error) => {
    if (failed) return;
    failed = true;
    const message = String(error?.message || error);
    document.getElementById('main').textContent = `Failed to start plugin: ${message}`;
    port?.postMessage({type: 'canopy-error', error: message});
  };
  window.addEventListener('error', (event) => fail(event.error || event.message));
  window.addEventListener('unhandledrejection', (event) => fail(event.reason));
  const initialize = async (event) => {
    if (event.source !== parent || event.data?.type !== 'canopy-init' || typeof event.data.nonce !== 'string' || event.ports.length !== 1) return;
    window.removeEventListener('message', initialize);
    port = event.ports[0];
    port.onmessage = (event) => {
      const message = event.data;
      if (message?.type !== 'rpc-result') return;
      const request = pending.get(message.id);
      if (!request) return;
      pending.delete(message.id);
      clearTimeout(request.timer);
      if (typeof message.error === 'string') request.reject(new Error(message.error));
      else if (typeof message.data === 'string') request.resolve({data: message.data});
      else request.reject(new Error('invalid RPC response'));
    };
    port.start();
    try {
      // Release Dioxus glue starts the app. Do not call its init export again.
      await import(config.module);
      // Dioxus 0.7 release glue starts Wasm asynchronously after module import.
      // Its completion marker is set only after Wasm initialization succeeds.
      const deadline = Date.now() + 25000;
      while (!globalThis.__dx_mainWasm && !failed) {
        if (Date.now() >= deadline) throw new Error('Wasm initialization timed out');
        await new Promise((resolve) => setTimeout(resolve, 10));
      }
      if (!failed) port.postMessage({type: 'canopy-started'});
    } catch (error) {
      fail(error);
    }
  };
  window.addEventListener('message', initialize);
  window.addEventListener('pagehide', close, {once: true});
  parent.postMessage({type: 'canopy-ready'}, '*');
})();
