// Runs in a world of its own beside the page. The page can neither see this
// code nor replace the DOM functions it uses. `this` is the element, if any.
function (op, ...args) {
    const node = this instanceof Node ? this : null;
    const up = n => n.assignedSlot || n.parentNode || n.host || null;
    const chain = n => { const all = []; for (; n; n = up(n)) all.push(n); return all; };
    const cut = (s, n) => s.length > n ? s.slice(0, n) + '…' : s;
    const squeeze = s => (s || '').replace(/\s+/g, ' ').trim();

    const describe = el => {
        if (!el) return {tag: 'nothing', text: ''};
        if (el.nodeType === Node.TEXT_NODE) el = el.parentNode;
        if (!(el instanceof Element)) return {tag: 'the page itself', text: ''};
        let tag = el.localName;
        if (el.id) tag += '#' + cut(el.id, 40);
        else if (el.classList.length) tag += '.' + cut([...el.classList].slice(0, 2).join('.'), 40);
        return {tag, text: cut(squeeze(el.getAttribute('aria-label') || el.innerText), 60)};
    };

    // Whether what is under the pointer belongs to the element.
    const covers = (el, hit) => {
        const line = chain(hit);
        if (line.includes(el)) return true;
        const slots = el.localName === 'slot' ? [el] : [...(el.querySelectorAll?.('slot') || [])];
        if (slots.some(s => s.assignedNodes({flatten: true}).some(n =>
            line.includes(n) || (n.nodeType === Node.TEXT_NODE && n.parentNode === hit)))) return true;
        // A styled control is often a label drawn over its input.
        return line.some(n => n.localName === 'label' && n.control === el);
    };

    const under = (el, x, y) => {
        const root = el.getRootNode();
        return root.elementFromPoint ? root.elementFromPoint(x, y) : document.elementFromPoint(x, y);
    };

    const view = () => ({width: document.documentElement.clientWidth || innerWidth,
                         height: document.documentElement.clientHeight || innerHeight});

    const boxes = el => [...el.getClientRects()].filter(r => r.width > 0 && r.height > 0);

    const invisible = el => {
        if (!boxes(el).length) {
            for (const n of chain(el)) {
                if (n instanceof Element && getComputedStyle(n).display === 'none')
                    return {why: 'is not displayed', by: n === el ? null : describe(n)};
            }
            return {why: 'has no size'};
        }
        if (getComputedStyle(el).visibility !== 'visible') return {why: 'is not visible'};
        return null;
    };

    const disabled = el => el.matches(':disabled')
        || chain(el).some(n => n instanceof Element && n.getAttribute('aria-disabled') === 'true');

    // Every match, through open shadow roots. The page's own order comes first.
    const all = (selector, root) => {
        const found = [...root.querySelectorAll(selector)];
        for (const el of root.querySelectorAll('*')) {
            if (found.length >= 1000) break;
            if (el.shadowRoot) found.push(...all(selector, el.shadowRoot));
        }
        return found;
    };

    const hosts = root => root.shadowRoot
        || [...(root.querySelectorAll?.('*') || [])].some(el => el.shadowRoot);

    // innerText leaves out shadow roots. Walk what is drawn when there are any.
    const visible = root => {
        if (root instanceof Document) root = root.body || root.documentElement;
        if (!root) return '';
        if (!(root instanceof HTMLElement)) return root.textContent || '';
        if (!hosts(root)) return root.innerText;
        let out = '';
        const walk = n => {
            if (n.nodeType === Node.TEXT_NODE) {
                const s = n.data.replace(/\s+/g, ' ');
                out += /\s$/.test(out) || !out ? s.trimStart() : s;
                return;
            }
            if (!(n instanceof Element) || ['script', 'style', 'noscript', 'template'].includes(n.localName)) return;
            const style = getComputedStyle(n);
            if (style.display === 'none') return;
            const block = !/^(inline|contents)/.test(style.display) || n.localName === 'br';
            if (block && out && !out.endsWith('\n')) out = out.trimEnd() + '\n';
            const inner = n.shadowRoot ? n.shadowRoot.childNodes
                : n.localName === 'slot' && n.assignedNodes().length ? n.assignedNodes() : n.childNodes;
            for (const child of inner) walk(child);
            if (block && out && !out.endsWith('\n')) out = out.trimEnd() + '\n';
        };
        walk(root);
        return out.trim();
    };

    const TEXT = ['text', 'search', 'url', 'tel', 'email', 'password', 'number'];
    const kind = el => {
        if (el instanceof HTMLTextAreaElement) return 'text';
        if (el instanceof HTMLInputElement) {
            if (TEXT.includes(el.type)) return 'text';
            return ['date', 'time', 'datetime-local', 'month', 'week', 'color', 'range'].includes(el.type)
                ? 'set' : el.type;
        }
        if (el instanceof HTMLSelectElement) return 'select';
        return el.isContentEditable ? 'rich' : 'other';
    };

    const active = () => {
        let el = document.activeElement;
        while (el?.shadowRoot?.activeElement) el = el.shadowRoot.activeElement;
        return el;
    };

    const value = el => kind(el) === 'rich' ? el.innerText
        : el instanceof HTMLSelectElement ? [...el.selectedOptions].map(o => o.value).join('\n')
        : 'value' in el ? String(el.value)
        : el.getAttribute('aria-valuetext') ?? el.getAttribute('aria-valuenow');

    const choose = {
        document: () => [location.href, document.readyState, document.title],

        find: selector => {
            let found;
            try { found = all(selector, document); } catch { return null; }
            globalThis.slcFound = found;
            return found.length;
        },
        first: () => { const [el] = globalThis.slcFound || []; delete globalThis.slcFound; return el; },

        connected: () => node.isConnected,
        describe: () => describe(node),

        // Where a pointer reaches the element, in this frame's coordinates.
        point: () => {
            if (!node.isConnected) return {gone: true};
            const el = node instanceof Element ? node : node.parentElement;
            const hidden = invisible(el);
            if (hidden) return hidden;
            const {width, height} = view();
            let hit = null;
            const probe = () => {
                for (const r of boxes(el).slice(0, 4)) {
                    const left = Math.max(r.left, 0), right = Math.min(r.right, width);
                    const top = Math.max(r.top, 0), bottom = Math.min(r.bottom, height);
                    if (right <= left || bottom <= top) continue;
                    for (const [fx, fy] of [[.5, .5], [.25, .5], [.75, .5], [.5, .25], [.5, .75], [.1, .1], [.9, .9]]) {
                        const x = left + (right - left) * fx, y = top + (bottom - top) * fy;
                        const found = under(el, x, y);
                        if (found && covers(el, found)) return {x, y, disabled: disabled(el)};
                        hit ||= found;
                    }
                }
                return null;
            };
            const place = probe();
            if (place) return place;
            // Move the page only when no part can be reached where it is.
            hit = null;
            el.scrollIntoView({block: 'center', inline: 'center', behavior: 'instant'});
            return probe() || (hit ? {covered: describe(hit)} : {why: 'is outside the visible page'});
        },

        // `this` is a frame's element. Map a point in the frame to the page around it.
        outer: (x, y, check) => {
            for (const n of chain(node)) {
                if (!(n instanceof Element)) continue;
                const style = getComputedStyle(n);
                const m = style.transform === 'none' ? null : new DOMMatrix(style.transform);
                if (m && (!m.is2D || m.b || m.c) || style.rotate !== 'none' && style.rotate !== '0deg')
                    return {why: 'is in a rotated frame'};
            }
            const r = node.getBoundingClientRect(), style = getComputedStyle(node);
            const sx = r.width / node.offsetWidth, sy = r.height / node.offsetHeight;
            const px = r.left + (node.clientLeft + parseFloat(style.paddingLeft) + x) * sx;
            const py = r.top + (node.clientTop + parseFloat(style.paddingTop) + y) * sy;
            if (check) {
                const hit = under(node, px, py);
                if (hit !== node) return hit ? {covered: describe(hit)} : {why: 'is outside the visible part of its frame'};
            }
            return {x: px, y: py, sx, sy};
        },

        // Watch the next press. Hold back one that would land on something else.
        arm: () => {
            globalThis.slcGuard?.end();
            let expected = node;
            for (let n = node; n; n = n.getRootNode().host)
                if (n.getRootNode().mode === 'closed') expected = n.getRootNode().host;
            const guard = {hit: false, miss: null};
            const on = e => {
                if (!e.isTrusted) return;
                if (!guard.hit && !guard.miss) {
                    const path = e.composedPath();
                    if (path.includes(expected) || covers(node, path[0])) guard.hit = true;
                    else guard.miss = describe(path[0]);
                }
                if (guard.miss) { e.preventDefault(); e.stopImmediatePropagation(); }
            };
            const types = ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'auxclick', 'dblclick', 'contextmenu'];
            for (const type of types) addEventListener(type, on, {capture: true, passive: false});
            guard.end = () => { for (const type of types) removeEventListener(type, on, {capture: true}); };
            globalThis.slcGuard = guard;
        },
        disarm: () => {
            const guard = globalThis.slcGuard;
            if (!guard) return null;
            guard.end();
            delete globalThis.slcGuard;
            return {hit: guard.hit, miss: guard.miss};
        },

        focus: replace => {
            const type = kind(node);
            if (!node.isConnected) return {gone: true};
            const hidden = invisible(node);
            if (hidden) return hidden;
            if (disabled(node)) return {why: 'is disabled'};
            if (replace !== null && (node.readOnly || node.getAttribute('aria-readonly') === 'true'))
                return {why: 'is read-only'};
            if (type === 'set') return {type, input: node.type};
            node.focus();
            if (active() !== node && !(type === 'rich' && active()?.contains(node)))
                return {why: 'does not take the focus', type};
            if (type === 'text' && replace !== null) {
                // Number and email inputs have no caret to place, but can select all.
                if (replace) node.select();
                else try { node.setSelectionRange(node.value.length, node.value.length); } catch {}
            }
            if (type === 'rich' && replace !== null) {
                const range = document.createRange();
                range.selectNodeContents(node);
                if (!replace) range.collapse(false);
                const selection = node.getRootNode().getSelection?.() || getSelection();
                selection.removeAllRanges();
                selection.addRange(range);
            }
            return {type, input: node.type, empty: !value(node)};
        },
        set: text => {
            node.focus();
            node.value = text;
            node.dispatchEvent(new Event('input', {bubbles: true, composed: true}));
            node.dispatchEvent(new Event('change', {bubbles: true}));
            return node.value === text || node.value.toLowerCase() === text.toLowerCase();
        },
        focused: () => { const el = active(); return el && el !== document.body ? describe(el) : null; },

        select: wanted => {
            if (!(node instanceof HTMLSelectElement)) return {other: true};
            if (disabled(node)) return {why: 'is disabled'};
            if (wanted.length > 1 && !node.multiple) return {single: true};
            const options = [...node.options];
            const label = o => squeeze(o.label || o.text);
            const chosen = [], missing = [];
            for (const want of wanted) {
                const o = options.find(o => o.value === want) || options.find(o => label(o) === squeeze(want));
                if (!o || o.disabled || o.closest('optgroup')?.disabled) missing.push(want);
                else chosen.push(o);
            }
            if (missing.length) return {missing, options: options.filter(o => !o.disabled).map(label).slice(0, 50)};
            node.focus();
            const changed = options.some(o => o.selected !== chosen.includes(o));
            if (changed) {
                if (node.multiple) for (const o of options) o.selected = chosen.includes(o);
                else chosen[0].selected = true;
                node.dispatchEvent(new Event('input', {bubbles: true, composed: true}));
                node.dispatchEvent(new Event('change', {bubbles: true}));
            }
            return {chosen: chosen.map(label), changed};
        },
        checked: () => {
            if (node instanceof HTMLInputElement && ['checkbox', 'radio'].includes(node.type))
                return node.indeterminate ? 'mixed' : node.checked;
            const el = node.control || node;
            if (el !== node && ['checkbox', 'radio'].includes(el.type)) return el.checked;
            const state = node.getAttribute('aria-checked') ?? node.getAttribute('aria-pressed');
            return state === null ? null : state === 'true' ? true : state === 'mixed' ? 'mixed' : false;
        },
        radio: () => (node.control || node).type === 'radio' || node.getAttribute('role') === 'radio',

        files: () => {
            const input = node.control || node;
            const el = input instanceof HTMLInputElement && input.type === 'file' ? input
                : node.querySelector?.('input[type=file]');
            if (!el) return null;
            globalThis.slcFound = [el];
            return {multiple: el.multiple || el.webkitdirectory, disabled: el.disabled};
        },

        text: () => visible(node || document),
        value: () => {
            if (node instanceof HTMLInputElement && node.type === 'password')
                return {password: node.value.length};
            const v = value(node);
            return v === null ? {none: true} : {value: v};
        },
        attribute: name => node.getAttribute(name),

        box: () => {
            if (!node.isConnected) return {gone: true};
            const hidden = invisible(node);
            if (hidden) return hidden;
            const r = node.getBoundingClientRect();
            return {x: r.left, y: r.top, width: r.width, height: r.height};
        },
        page: () => {
            const d = document.scrollingElement || document.documentElement;
            return {left: scrollX, top: scrollY, width: Math.max(d.scrollWidth, innerWidth),
                    height: Math.max(d.scrollHeight, innerHeight), scale: devicePixelRatio,
                    seen: [innerWidth, innerHeight]};
        },
        reveal: () => {
            if (!node.isConnected) return {gone: true};
            const hidden = invisible(node);
            if (hidden) return hidden;
            node.scrollIntoView({block: 'center', inline: 'center', behavior: 'instant'});
            return {};
        },
        // The box that a wheel over this point would move.
        scrolled: (horizontal) => {
            const moves = n => {
                if (!(n instanceof Element) || n === document.documentElement || n === document.body) return false;
                const style = getComputedStyle(n);
                return horizontal ? n.scrollWidth > n.clientWidth && /auto|scroll/.test(style.overflowX)
                    : n.scrollHeight > n.clientHeight && /auto|scroll/.test(style.overflowY);
            };
            const el = (node && chain(node).find(moves)) || document.scrollingElement || document.documentElement;
            return horizontal ? [Math.round(el.scrollLeft), el.scrollWidth - el.clientWidth]
                : [Math.round(el.scrollTop), el.scrollHeight - el.clientHeight];
        },

        under: (x, y) => {
            globalThis.slcFound = [document.elementFromPoint(x, y) || document.body || document.documentElement];
        },

        shown: () => !invisible(node),
        anyShown: () => {
            const found = globalThis.slcFound || [];
            delete globalThis.slcFound;
            return found.some(el => !invisible(el));
        },
        holds: text => squeeze(visible(document)).toLowerCase().includes(squeeze(text).toLowerCase()),
    };
    return choose[op](...args);
}
