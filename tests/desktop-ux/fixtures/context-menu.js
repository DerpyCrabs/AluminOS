// Ordinary application usage of the public native menu API.
addEventListener('aluminos-menu', event => performance.mark('aluminos.menu.selected.' + event.detail.id));
addEventListener('keydown', event => {
    if (event.key !== 'F6' && event.key !== 'F7') return;
    event.preventDefault();
    aluminosMenu.open(innerWidth - 32, 100, [
        {id: 1, label: 'Disabled', disabled: true},
        {id: 2, label: 'Actions', children: [{id: 9, label: 'Choose nested action'}]},
        {id: 3, label: 'Select'},
    ]);
    if (event.key === 'F7') setTimeout(() => {
        performance.mark('aluminos.menu.work.start');
        const until = performance.now() + 600;
        while (performance.now() < until) {}
        performance.mark('aluminos.menu.work.end');
    }, 1000);
});
