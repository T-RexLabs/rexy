const connectors = {
  prometheus: 'Prometheus', grafana: 'Grafana', loki: 'Loki', sentry: 'Sentry', slack: 'Slack',
};
const sourceNames = {
  Grafana: { overview: 'Dashboard overview' },
  Loki: { recent: 'Recent logs' },
};
const pageSize = 24;
const collator = new Intl.Collator(undefined, { sensitivity: 'base', numeric: true });

function node(tag, text, className) {
  const item = document.createElement(tag);
  item.textContent = text;
  if (className) item.className = className;
  return item;
}

function decode(value) {
  try { return decodeURIComponent(value); } catch { return value; }
}

function title(value) {
  return value.charAt(0).toLocaleUpperCase() + value.slice(1);
}

export function sourceRecords(signals) {
  const records = [];
  for (const signal of signals || []) {
    for (const reference of signal.references) {
      let url;
      try { url = new URL(reference); } catch { /* Plain references are also inspectable. */ }
      const connector = Object.hasOwn(connectors, url?.hostname) ? connectors[url.hostname] : url?.hostname || 'Other';
      const service = signal.service;
      const path = (url?.pathname ?? reference).split('/').filter(Boolean).at(-1);
      const label = path ? decode(path).replace(/[-_]+/g, ' ') : connector;
      const names = Object.hasOwn(sourceNames, connector) ? sourceNames[connector] : {};
      const name = Object.hasOwn(names, label) ? names[label] : title(label);
      const href = url && ['http:', 'https:'].includes(url.protocol) ? url.href : undefined;
      records.push({ id: records.length, name, connector, service, reference, href, summary: signal.summary });
    }
  }
  return records;
}

export function matchingSources(records, { query, service, connector, sort }) {
  const words = query.toLocaleLowerCase().trim().split(/\s+/).filter(Boolean);
  const rows = records.filter(record => {
    const haystack = [record.name, record.connector, record.service, record.reference, record.summary].join(' ').toLocaleLowerCase();
    return (!service || record.service === service) && (!connector || record.connector === connector)
      && words.every(word => haystack.includes(word));
  });
  if (['name', 'connector', 'service'].includes(sort)) {
    rows.sort((a, b) => collator.compare(a[sort], b[sort]) || collator.compare(a.name, b.name));
  }
  return rows;
}

export function createSourceExplorer(dialog) {
  const field = id => dialog.querySelector('#source-' + id);
  const [search, service, connector, sort, list, detail, count, prev, next] =
    ['search', 'service', 'connector', 'sort', 'results', 'detail', 'count', 'prev', 'next'].map(field);
  let records = [];
  let selected;
  let page = 0;
  let opener;
  let startedOutside = false;

  function select(record) {
    selected = record?.id;
    for (const row of list.querySelectorAll('button')) {
      row.setAttribute('aria-pressed', String(Number(row.dataset.id) === selected));
    }
    detail.replaceChildren();
    if (!record) {
      detail.append(node('p', 'No sources match your filters.', 'meta'));
      return;
    }
    detail.append(
      node('h3', record.name),
      node('p', [record.connector, title(record.service)].filter(Boolean).join(' · '), 'meta'),
      node('p', record.summary, 'source-summary'),
      node('code', record.reference, 'reference'),
    );
    if (record.href) {
      const link = node('a', 'Open source ↗', 'source-link');
      link.href = record.href;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      detail.append(link);
    }
  }

  function render() {
    const rows = matchingSources(records, { query: search.value, service: service.value, connector: connector.value, sort: sort.value });
    const limit = Math.max(0, Math.ceil(rows.length / pageSize) - 1);
    page = Math.min(page, limit);
    const from = page * pageSize;
    const visible = rows.slice(from, from + pageSize);
    list.replaceChildren();
    for (const source of visible) {
      const item = node('li', '');
      const button = node('button', '', 'source-row');
      button.type = 'button';
      button.dataset.id = source.id;
      const name = node('strong', source.name);
      name.title = source.name;
      button.append(name, node('span', source.connector, 'meta'), node('span', title(source.service), 'meta'));
      button.addEventListener('click', () => select(source));
      item.append(button);
      list.append(item);
    }
    select(visible.find(source => source.id === selected) || visible[0]);
    count.textContent = rows.length ? `${from + 1}–${from + visible.length} of ${rows.length}` : '0 sources';
    prev.disabled = page === 0;
    next.disabled = page === limit;
    list.scrollTop = 0;
  }

  function move(direction, control) {
    page += direction;
    render();
    if (control.disabled) (direction < 0 ? next : prev).focus();
  }

  search.addEventListener('input', resetPage);
  for (const filter of [service, connector, sort]) filter.addEventListener('change', resetPage);
  prev.addEventListener('click', () => move(-1, prev));
  next.addEventListener('click', () => move(1, next));

  function resetPage() {
    page = 0;
    render();
  }

  function options(select, key, all) {
    const values = [...new Set(records.map(record => record[key]))].filter(Boolean).sort(collator.compare);
    select.replaceChildren(new Option(all, ''), ...values.map(value => new Option(title(value), value)));
  }

  function onBackdrop(event) {
    if (event.target !== dialog) return false;
    const bounds = dialog.getBoundingClientRect();
    return event.clientX < bounds.left || event.clientX >= bounds.right
      || event.clientY < bounds.top || event.clientY >= bounds.bottom;
  }

  dialog.addEventListener('pointerdown', event => { startedOutside = event.button === 0 && onBackdrop(event); });
  dialog.addEventListener('click', event => {
    if (startedOutside && onBackdrop(event)) dialog.close();
    startedOutside = false;
  });

  dialog.addEventListener('close', () => {
    const target = opener;
    opener = undefined;
    startedOutside = false;
    target?.()?.focus({ preventScroll: true });
  });

  return function open(sources, { filter = '', citation, restoreFocus } = {}) {
    records = sources;
    selected = citation;
    opener = restoreFocus;
    options(service, 'service', 'All services');
    options(connector, 'connector', 'All connectors');
    service.value = filter;
    search.value = '';
    sort.value = 'captured';
    page = citation === undefined ? 0 : Math.floor(citation / pageSize);
    render();
    if (!dialog.open) dialog.showModal();
    if (citation !== undefined) list.querySelector('[aria-pressed="true"]')?.scrollIntoView({ block: 'nearest' });
    search.focus({ preventScroll: true });
  };
}
