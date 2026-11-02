// F6 runs real parser/CSSOM isolation checks in independent Documents.
addEventListener('keydown', async event => {
  if (event.key !== 'F6') return;
  const frames = [];
  const assert = (value, message) => { if (!value) throw Error(message); };
  const sheet = '.probe{color:rgb(12, 34, 56);background-image:url(pixel.png);width:10}\n' +
    '@media (min-width: 1px){.probe{border-top-width:3px;border-top-style:solid}}\n' +
    Array.from({length: 300}, (_, i) => `.unused${i}{padding:${i % 10}px}`).join('\n');
  async function documentAt(path, css = sheet, quirks = false) {
    const frame = document.createElement('iframe');
    frame.width = '300'; frame.height = '80';
    frames.push(frame);
    const loaded = new Promise(resolve => frame.onload = resolve);
    frame.srcdoc = `${quirks ? '' : '<!doctype html>'}<base href="https://aluminos.test/${path}/"><style>${css}</style><div class="probe">Independent CSSOM</div>`;
    document.body.append(frame); await loaded;
    return frame.contentDocument;
  }
  try {
    const a = await documentAt('a');
    const b = await documentAt('b');
    const style = doc => doc.defaultView.getComputedStyle(doc.querySelector('.probe'));
    assert(style(a).color === 'rgb(12, 34, 56)' && style(b).color === style(a).color, 'cache hit changed styles');
    assert(style(a).backgroundImage.includes('/a/pixel.png') && style(b).backgroundImage.includes('/b/pixel.png'), 'base URL leaked');
    assert(a.styleSheets[0] !== b.styleSheets[0], 'CSSOM shared');
    a.styleSheets[0].cssRules[0].style.color = 'rgb(90, 80, 70)';
    assert(style(a).color === 'rgb(90, 80, 70)' && style(b).color === 'rgb(12, 34, 56)', 'declaration mutation leaked');
    a.styleSheets[0].deleteRule(1);
    assert(style(b).borderTopWidth === '3px', 'rule deletion leaked');
    // Same source after CSSOM mutation must instantiate the pristine syntax.
    const c = await documentAt('c');
    assert(style(c).color === 'rgb(12, 34, 56)' && style(c).borderTopWidth === '3px', 'mutated cache entry');
    const changed = await documentAt('d', sheet.replace('12, 34, 56', '45, 67, 89'));
    assert(style(changed).color === 'rgb(45, 67, 89)', 'stale source cache');
    // Exercise eviction and rebuilding an entry after its original documents die.
    for (const frame of frames.splice(0)) frame.remove();
    for (let i = 0; i < 6; i++) await documentAt('evict', sheet + `\n.evict${i}{color:red}`);
    const reopened = await documentAt('reopened');
    assert(style(reopened).color === 'rgb(12, 34, 56)', 'eviction changed syntax');
    const quirks = await documentAt('quirks', sheet, true);
    assert(quirks.compatMode === 'BackCompat' && style(quirks).width === '10px' && style(reopened).width !== '10px', 'quirks context leaked');
    document.querySelector('#result').style.background = 'rgb(30,160,80)';
    performance.mark('aluminos.css-syntax.pass');
  } catch (error) {
    document.querySelector('#result').textContent = String(error);
    console.error(error);
    performance.mark('aluminos.css-syntax.fail');
  } finally { for (const frame of frames) frame.remove(); }
});
