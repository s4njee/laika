(() => {
    const viewer = document.querySelector('#full-size');
    if (typeof viewer.showModal !== 'function') return;

    const panel = viewer.querySelector('.viewer-photo');
    const image = panel.querySelector('img');
    const caption = panel.querySelector('p');
    const status = viewer.querySelector('[role="status"]');
    const photos = Array.from(document.querySelectorAll('a.photo:not([download]), a.photo[data-lightbox]'), link => {
        const figure = link.closest('figure');
        return {
            link,
            hash: `#${figure.id.slice('photo-'.length)}`,
            alt: link.querySelector('img').alt,
            caption: figure.querySelector('figcaption').textContent,
        };
    });
    viewer.querySelector('.viewer-navigation').hidden = photos.length < 2;

    let current;
    let opener;
    let returnHash;
    let touch;

    function setHash(hash) {
        if (location.hash !== hash) {
            history.replaceState(history.state, '', hash || location.href.split('#')[0]);
        }
    }

    function show(index) {
        current = index;
        const photo = photos[index];
        image.alt = photo.alt;
        image.src = photo.link.dataset.lightbox === 'gallery'
            ? photo.link.querySelector('img').src : photo.link.href;
        caption.textContent = photo.caption;
        status.textContent = `${index + 1} of ${photos.length}`;
        setHash(photo.hash);
    }

    function open(index, previousHash) {
        show(index);
        if (!viewer.open) {
            opener = photos[index].link;
            returnHash = previousHash;
            viewer.showModal();
        }
    }

    function move(step) {
        if (photos.length > 1) show((current + step + photos.length) % photos.length);
    }

    function openFromHash() {
        const index = photos.findIndex(photo => photo.hash === location.hash);
        if (index !== -1) open(index, '');
        else if (viewer.open) viewer.close();
    }

    for (const [index, { link }] of photos.entries()) {
        link.setAttribute('aria-haspopup', 'dialog');
        link.addEventListener('click', event => {
            if (event.defaultPrevented || event.button !== 0 || event.ctrlKey ||
                event.metaKey || event.altKey || event.shiftKey) return;
            event.preventDefault();
            open(index, location.hash);
        });
    }

    viewer.querySelector('.viewer-previous').addEventListener('click', () => move(-1));
    viewer.querySelector('.viewer-next').addEventListener('click', () => move(1));
    viewer.addEventListener('keydown', event => {
        if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
            event.preventDefault();
            move(event.key === 'ArrowLeft' ? -1 : 1);
        }
    });
    viewer.addEventListener('close', () => {
        if (viewer.open) return;
        if (location.hash === photos[current].hash) setHash(returnHash);
        image.removeAttribute('src');
        touch = null;
        opener.focus();
    });

    panel.addEventListener('touchstart', event => {
        touch = event.touches.length === 1 ? event.touches[0] : null;
    }, { passive: true });
    panel.addEventListener('touchcancel', () => { touch = null; });
    panel.addEventListener('touchend', event => {
        const start = touch;
        touch = null;
        if (!start || event.touches.length) return;
        const end = Array.from(event.changedTouches).find(point => point.identifier === start.identifier);
        if (!end) return;
        const dx = end.clientX - start.clientX;
        const dy = end.clientY - start.clientY;
        if (Math.abs(dx) >= 64 && Math.abs(dx) > 1.5 * Math.abs(dy)) move(dx < 0 ? 1 : -1);
    }, { passive: true });

    window.addEventListener('hashchange', openFromHash);
    openFromHash();
})();
