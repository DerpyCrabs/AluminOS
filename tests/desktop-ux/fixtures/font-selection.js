// Test the real generic-family path, not the CSS declaration returned verbatim.
addEventListener('keydown', event => {
  if (event.key !== 'F6') return;
  const result = document.querySelector('#result');
  const title = document.createElement('h2');
  title.textContent = 'Native font selection';
  document.body.replaceChildren(title, result);
  result.textContent = '';
  result.style.cssText = 'width:auto;height:auto;padding:12px;background:#eee;color:#111';
  const text = 'iiii WWWW 0123456789 Привет мир';
  const families = [
    ['sans-serif', 'Liberation Sans'], ['system-ui', 'Liberation Sans'],
    ['ui-sans-serif', 'Liberation Sans'], ['ui-rounded', 'Liberation Sans'],
    ['serif', 'Liberation Serif'], ['ui-serif', 'Liberation Serif'],
    ['monospace', 'Liberation Mono'], ['ui-monospace', 'Liberation Mono'],
  ];
  const context = document.createElement('canvas').getContext('2d');
  const measure = (family, style, content = text) => {
    context.font = `${style} 24px ${family}`;
    const span = document.createElement('span');
    span.textContent = content;
    span.style.cssText = `display:inline-block;white-space:pre;font:${style} 24px ${family}`;
    result.append(span);
    const width = span.getBoundingClientRect().width;
    span.remove();
    return [context.measureText(content).width, width];
  };
  try {
    for (const [generic, family] of families) {
      for (const style of ['normal', 'bold', 'italic']) {
        const actual = measure(generic, style);
        const expected = measure(`"${family}"`, style);
        if (actual.some((width, index) => Math.abs(width - expected[index]) > 0.1))
          throw Error(`${generic}/${style}: ${actual} differs from ${family}: ${expected}`);
      }
      const row = document.createElement('div');
      row.style.cssText = `font:18px ${generic}`;
      row.textContent = `${generic}: ${text}`;
      result.append(row);
    }
    for (const style of ['normal', 'bold', 'italic']) {
      const quoted = measure('"system-ui", monospace', style);
      const mono = measure('monospace', style);
      const upper = measure('SYSTEM-UI', style);
      const sans = measure('ui-sans-serif', style);
      if (quoted.some((value, index) => Math.abs(value - mono[index]) > 0.1))
        throw Error('quoted system-ui was treated as a generic');
      if (upper.some((value, index) => Math.abs(value - sans[index]) > 0.1))
        throw Error('system-ui generic is case sensitive');
    }
    const narrow = measure('sans-serif', 'normal', 'iiii')[0];
    const wide = measure('sans-serif', 'normal', 'WWWW')[0];
    if (wide < narrow * 2) throw Error('sans-serif became monospaced');
    const monoI = measure('monospace', 'normal', 'iiii')[0];
    const monoW = measure('monospace', 'normal', 'WWWW')[0];
    if (Math.abs(monoI - monoW) > 0.1) throw Error('monospace became proportional');
    result.style.border = '4px solid rgb(30,160,80)';
    performance.mark('aluminos.font-selection.pass');
  } catch (error) {
    result.textContent = String(error);
    result.style.border = '4px solid rgb(180,50,70)';
    console.error(error);
    performance.mark('aluminos.font-selection.fail');
  }
});
