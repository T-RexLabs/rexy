import { element as node, modal } from './ui.js';

const connectors = {
  prometheus: 'Prometheus', grafana: 'Grafana', loki: 'Loki', sentry: 'Sentry', slack: 'Slack',
};
const sourceNames = {
  Grafana: { overview: 'Dashboard overview' },
  Loki: { recent: 'Recent logs' },
};
const pageSize = 24;
const collator = new Intl.Collator(undefined, { sensitivity: 'base', numeric: true });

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
      const evidence = signal.evidence?.find(record => record.reference === reference);
      const connector = Object.hasOwn(connectors, url?.hostname) ? connectors[url.hostname] : url?.hostname || 'Other';
      const service = signal.service;
      const path = (url?.pathname ?? reference).split('/').filter(Boolean).at(-1);
      const label = path ? decode(path).replace(/[-_]+/g, ' ') : connector;
      const names = Object.hasOwn(sourceNames, connector) ? sourceNames[connector] : {};
      const name = Object.hasOwn(names, label) ? names[label] : title(label);
      const href = url && ['http:', 'https:'].includes(url.protocol) ? url.href : undefined;
      const observed = evidence && new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(evidence.observed_at);
      const origin = evidence?.kind === 'simulation' ? 'Simulation' : evidence?.connection;
      records.push({
        id: records.length, name: evidence?.caption || name, connector, service, reference, href,
        summary: evidence ? [evidence.detail, origin, observed].filter(Boolean).join(' · ') : signal.summary,
      });
    }
  }
  return records;
}

export function matchingSources(records, { query, service, connector, sort }) {
  const words = query.toLocaleLowerCase().trim().split(/\s+/).filter(Boolean);
  const rows = records.filter(record => {
    const haystack = [record.name, record.connector, record.service, record.reference, record.summary, record.sharedBy].join(' ').toLocaleLowerCase();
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
  let documentMode = false;
  let selected;
  let page = 0;
  const openModal = modal(dialog, { dismissOnBackdrop: true });

  function select(record) {
    selected = record?.id;
    for (const row of list.querySelectorAll('button')) {
      row.setAttribute('aria-pressed', String(Number(row.dataset.id) === selected));
    }
    detail.replaceChildren();
    if (!record) {
      detail.append(node('p', documentMode ? 'No documents match your filters.' : 'No sources match your filters.', 'meta'));
      return;
    }
    const fields = node('dl', undefined, 'source-facts');
    const metadata = documentMode ? [
      ['Source', record.connector], ['Type', title(record.service)], ['Shared by', record.sharedBy], ['Activity', record.activity],
    ] : [['Connector', record.connector], ['Service', title(record.service)]];
    for (const [label, value] of metadata) {
      if (!value) continue;
      const field = node('div');
      field.append(node('dt', label), node('dd', value));
      fields.append(field);
    }
    const reference = node('div', undefined, 'source-reference');
    reference.append(node('h4', 'Reference'), node('code', record.reference, 'reference'));
    detail.append(node('h3', record.name), fields, node('p', record.summary, 'source-summary'), reference);
    if (record.href) {
      const link = node('a', documentMode ? 'Open original ↗' : 'Open source ↗', 'source-link');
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
    count.textContent = rows.length ? `${from + 1}–${from + visible.length} of ${rows.length}` : documentMode ? '0 documents' : '0 sources';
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
  search.addEventListener('keydown', event => {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    dialog.close();
  });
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

  return function open(sources, { filter = '', citation, restoreFocus, documents = false } = {}) {
    records = sources;
    documentMode = documents;
    field('title').textContent = documents ? 'Documents' : 'Sources';
    dialog.querySelector('.explorer-close').setAttribute('aria-label', documents ? 'Close documents' : 'Close sources');
    list.setAttribute('aria-label', documents ? 'Matching documents' : 'Matching sources');
    detail.setAttribute('aria-label', documents ? 'Document preview' : 'Selected source');
    search.placeholder = documents ? 'Title, person, or content' : 'Name, service, or reference';
    field('service-label').textContent = documents ? 'Type' : 'Service';
    field('connector-label').textContent = documents ? 'Source' : 'Connector';
    for (const [index, label] of (documents ? ['Document', 'Source', 'Type'] : ['Source', 'Connector', 'Service']).entries()) {
      dialog.querySelectorAll('.source-columns span')[index].textContent = label;
    }
    sort.options[0].textContent = documents ? 'Most recent' : 'Capture order';
    sort.options[2].textContent = documents ? 'Source A–Z' : 'Connector A–Z';
    sort.options[3].textContent = documents ? 'Type A–Z' : 'Service A–Z';
    selected = citation;
    options(service, 'service', documents ? 'All types' : 'All services');
    options(connector, 'connector', documents ? 'All sources' : 'All connectors');
    service.value = filter;
    search.value = '';
    sort.value = 'captured';
    page = citation === undefined ? 0 : Math.floor(citation / pageSize);
    render();
    openModal({ focus: search, restoreFocus });
    if (citation !== undefined) list.querySelector('[aria-pressed="true"]')?.scrollIntoView({ block: 'nearest' });
  };
}
