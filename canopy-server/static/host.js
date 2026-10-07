// Shared by the minimal server host and the Dioxus host entrypoint.
(async () => {
  const container = document.getElementById('plugin-host');
  if (!container || container.dataset.started) return;
  container.dataset.started = 'true';
  container.textContent = 'Loading plugin…';
  let frame;
  let port;
  let timer;
  let listener;
  const cleanup = () => {
    clearTimeout(timer);
    if (listener) window.removeEventListener('message', listener);
    if (port) port.close();
  };
  const fail = (error) => {
    cleanup();
    container.replaceChildren();
    container.textContent = `Failed to load plugin: ${error.message || error}`;
  };
  try {
    const response = await fetch('/api/runtime/root', {cache: 'no-cache'});
    if (!response.ok) throw new Error(`root lookup returned ${response.status}`);
    const root = await response.json();
    const url = new URL(root.entrypoint, location.origin);
    if (url.origin !== location.origin || !url.pathname.startsWith('/plugins/')) throw new Error('invalid plugin entrypoint');
    frame = document.createElement('iframe');
    frame.src = url.href;
    frame.title = `${root.name} ${root.version}`;
    frame.setAttribute('sandbox', 'allow-scripts');
    frame.referrerPolicy = 'no-referrer';
    frame.style.cssText = 'position:fixed;inset:0;width:100%;height:100%;border:0;background:white';
    const nonce = crypto.randomUUID();
    listener = (event) => {
      if (event.source !== frame.contentWindow || event.data?.type !== 'canopy-ready') return;
      // Opaque origin is expected; event.source, not event.origin, identifies the frame.
      window.removeEventListener('message', listener);
      const channel = new MessageChannel();
      port = channel.port1;
      port.onmessage = (event) => {
        const message = event.data;
        if (message?.type === 'canopy-started') { clearTimeout(timer); return; }
        if (message?.type === 'canopy-error') { fail(new Error(String(message.error))); return; }
        if (message?.type !== 'rpc' || typeof message.id !== 'string') return;
        if (typeof message.data !== 'string' || message.data.length > 65536) {
          port.postMessage({type: 'rpc-result', id: message.id, error: 'RPC expects a string of at most 65536 characters'});
          return;
        }
        // Initial host capability: echo only. No backend Wasm or object permissions.
        port.postMessage({type: 'rpc-result', id: message.id, data: `Echo: ${message.data}`});
      };
      frame.contentWindow.postMessage({type: 'canopy-init', nonce}, '*', [channel.port2]);
    };
    window.addEventListener('message', listener);
    frame.onerror = () => fail(new Error('frame navigation failed'));
    timer = setTimeout(() => fail(new Error('plugin startup timed out')), 30000);
    container.replaceChildren(frame);
    const observer = new MutationObserver(() => {
      if (!frame.isConnected) { cleanup(); observer.disconnect(); }
    });
    observer.observe(container, {childList: true});
    window.addEventListener('pagehide', () => {cleanup(); observer.disconnect();}, {once: true});
  } catch (error) { fail(error); }
})();
