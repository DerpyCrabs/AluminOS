(() => {
  const cases = [['default', 'A'], ['default', 'A'], ['no-store', 'B'],
    ['default', 'A'], ['reload', 'B'], ['default', 'B'], ['no-cache', 'C'], ['default', 'C']];
  let step = 0, busy = false;
  window.addEventListener('keydown', async event => {
    if (event.key !== 'F6' || busy || step === cases.length) return;
    event.preventDefault(); busy = true;
    const current = step++, [cache, expected] = cases[current];
    try {
      const response = await fetch('/assets/cache-value.txt', {cache});
      if (response.status !== 200 || await response.text() !== expected) throw Error('wrong cached representation');
      performance.mark(`aluminos.cache.${current}.pass`);
      document.getElementById('result').textContent = `Cache check ${current + 1} passed`;
    } catch (error) {
      performance.mark(`aluminos.cache.${current}.fail`);
      document.getElementById('result').textContent = String(error);
    } finally { busy = false; }
  });
})();
