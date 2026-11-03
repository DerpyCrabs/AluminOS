// Loaded only into the owned benchmark fixture. Uses the normal observation ABI.
// Reserved operation/path tags distinguish this workload from application data.
(() => {
  if (globalThis.derpDesktop) throw new Error("Browser workload must not have the application bridge");
  const pulseTag = 0x57505247, workTag = 0x57574f52;
  let sequence = 0, busy = false, running = true;
  const mark = (phase, operation, tag) => {
    const name = phase === 15 ? 'aluminos.peer.pulse' :
      `aluminos.work.${operation === 0xe0000001 ? 'js' : 'layout'}.${phase === 16 ? 'start' : 'end'}`;
    performance.mark(name);
    performance.clearMarks(name);
  };
  const indicator = document.createElement('div');
  indicator.style.cssText = 'position:fixed;right:8px;bottom:8px;width:24px;height:24px;z-index:2147483647;pointer-events:none';
  document.body.append(indicator);
  function pulse() {
    if (!running) return;
    const token = 0xf0000000 + ++sequence;
    indicator.style.background = sequence % 2 ? '#00ee88' : '#8844ee';
    mark(15, token, pulseTag);
    requestAnimationFrame(pulse);
  }
  requestAnimationFrame(pulse);
  window.addEventListener('keydown', event => {
    if (event.key === 'F7') {
      event.preventDefault();
      if (running) {
        running = false;
        performance.mark('aluminos.peer.stopped');
        performance.clearMarks('aluminos.peer.stopped');
      }
      return;
    }
    if (busy || !['F8', 'F9'].includes(event.key)) return;
    event.preventDefault();
    busy = true;
    const operation = event.key === 'F8' ? 0xe0000001 : 0xe0000002;
    const node = document.createElement('div');
    node.style.cssText = 'position:absolute;left:0;top:0;width:100px;height:10px;contain:strict';
    document.body.append(node);
    mark(16, operation, workTag);
    const until = performance.now() + 600;
    let value = 0;
    // Finite work, no promise/timer/yield inside the interval. F9 also forces
    // genuine style/layout, rather than simulating it with a host-side sleep.
    while (performance.now() < until) {
      value++;
      if (event.key === 'F9') {
        node.style.width = `${100 + value % 100}px`;
        value += node.offsetWidth;
      }
    }
    node.remove();
    mark(17, operation, workTag);
    busy = false;
  });
})();
