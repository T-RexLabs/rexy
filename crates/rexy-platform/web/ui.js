export function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

export function button(text, action, className = 'secondary') {
  const node = element('button', text, className);
  node.type = 'button';
  node.addEventListener('click', action);
  return node;
}

export function searchField(label) {
  const search = element('input');
  search.type = 'search';
  search.setAttribute('aria-label', label);
  search.placeholder = label;
  return search;
}

export function icon(name) {
  const namespace = 'http://www.w3.org/2000/svg';
  const image = document.createElementNS(namespace, 'svg');
  image.setAttribute('class', 'icon');
  image.setAttribute('aria-hidden', 'true');
  const use = document.createElementNS(namespace, 'use');
  use.setAttribute('href', '#icon-' + name);
  image.append(use);
  return image;
}

export function sectionMark(name) {
  const mark = element('span', undefined, 'section-mark');
  mark.setAttribute('aria-hidden', 'true');
  mark.append(icon(name));
  return mark;
}

export function statusBadge(label, state) {
  const badge = element('span', label, 'work-state');
  badge.dataset.state = state;
  return badge;
}

export function modal(dialog, { dismissOnBackdrop = false } = {}) {
  let opener;
  let startedOutside = false;

  if (dismissOnBackdrop) {
    function outside(event) {
      if (event.target !== dialog) return false;
      const bounds = dialog.getBoundingClientRect();
      return event.clientX < bounds.left || event.clientX >= bounds.right
        || event.clientY < bounds.top || event.clientY >= bounds.bottom;
    }

    dialog.addEventListener('pointerdown', event => {
      startedOutside = event.button === 0 && outside(event);
    });
    dialog.addEventListener('click', event => {
      if (startedOutside && outside(event)) dialog.close();
      startedOutside = false;
    });
  }

  dialog.addEventListener('close', () => {
    if (dialog.open) return;
    const target = opener?.();
    opener = undefined;
    startedOutside = false;
    if (target?.isConnected) target.focus({ preventScroll: true });
  });

  return function open({ focus, restoreFocus } = {}) {
    if (!dialog.open) {
      const active = document.activeElement;
      opener = restoreFocus ?? (() => active);
      dialog.showModal();
    }
    focus?.focus({ preventScroll: true });
  };
}
