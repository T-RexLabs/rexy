import { button, element, statusBadge } from './ui.js';

const shortDate = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });

export function needsAttention(job) {
  return ['needs_confirmation', 'needs_review', 'failed'].includes(job.status);
}

function searchField(label, placeholder) {
  const search = element('input');
  search.type = 'search';
  search.setAttribute('aria-label', label);
  search.placeholder = placeholder;
  return search;
}

function heading(title) {
  const header = element('header', undefined, 'workspace-surface-heading');
  header.append(element('h2', title));
  return header;
}

export function workspaceIndex({ entries, current, workflowDraft }) {
  const root = element('section', undefined, 'workspace-surface directory');
  const header = heading(workflowDraft ? 'Choose a workspace for this draft' : 'Shared workspaces');
  const search = searchField('Search workspaces', 'Search workspaces');
  const list = element('ul', undefined, 'section-links');
  const empty = element('p', undefined, 'workspace-pane meta');
  const sorted = entries.slice().sort((a, b) => a.name.localeCompare(b.name));

  function render() {
    const query = search.value.trim().toLocaleLowerCase();
    const matches = sorted.filter(entry => entry.name.toLocaleLowerCase().includes(query));
    list.replaceChildren(...matches.map(entry => {
      const row = element('li');
      const link = element('a', entry.name, 'directory-row');
      link.href = entry.path + (workflowDraft ? '?view=home' : '');
      if (entry.path === current) link.append(element('span', 'Current workspace', 'meta'));
      if (workflowDraft) {
        link.addEventListener('click', event => {
          if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
          sessionStorage.setItem('rexy-workflow-draft:' + entry.path, workflowDraft);
        });
      }
      row.append(link);
      return row;
    }));
    empty.hidden = matches.length > 0;
    empty.textContent = entries.length ? 'No matching workspaces.' : 'No shared workspaces are available.';
  }

  if (entries.length > 5) header.append(search);
  search.addEventListener('input', render);
  root.append(header, list, empty);
  render();
  return root;
}

export function activityPage({ titleOf, statusLabel, isPending, renderDetails, report }) {
  const root = element('section', undefined, 'workspace-surface activity-page');
  const tools = element('header', undefined, 'workspace-surface-heading activity-tools');
  const search = searchField('Search activity', 'Search activity');
  const filter = element('select');
  filter.setAttribute('aria-label', 'Filter activity');
  const filters = {
    all: () => true,
    attention: needsAttention,
    running: isPending,
    finished: job => !isPending(job) && !needsAttention(job),
  };
  for (const [value, label] of [['all', 'All statuses'], ['attention', 'Needs attention'], ['running', 'In progress'], ['finished', 'Finished']]) {
    filter.append(new Option(label, value));
  }
  tools.append(search, filter);
  const columns = element('div', undefined, 'workspace-columns activity-columns');
  const feed = element('section', undefined, 'activity-feed');
  feed.setAttribute('aria-label', 'Activity entries');
  const list = element('ul', undefined, 'section-links');
  const count = element('p', undefined, 'workspace-pane meta');
  count.setAttribute('role', 'status');
  feed.append(list, count);
  const detail = element('section', undefined, 'workspace-pane activity-detail');
  detail.setAttribute('aria-label', 'Selected activity');
  columns.append(feed, detail);
  root.append(tools, columns);

  let jobs = [];
  let ready = false;
  let selected;
  let detailSnapshot;

  function render({ resetScroll = false } = {}) {
    const query = search.value.trim().toLocaleLowerCase();
    const rows = jobs.filter(job => filters[filter.value](job) && titleOf(job).toLocaleLowerCase().includes(query));
    const active = rows.find(job => job.key === selected) || rows[0];
    selected = active?.key;
    const focused = root.contains(document.activeElement) ? document.activeElement.dataset.focus : undefined;
    const scroll = resetScroll ? 0 : list.scrollTop;
    list.replaceChildren(...rows.map(job => {
      const row = element('li');
      const pick = button(titleOf(job), () => {
        selected = job.key;
        report();
        render();
      }, 'activity-entry');
      pick.dataset.focus = 'activity-' + job.key;
      pick.setAttribute('aria-pressed', String(job.key === selected));
      const info = element('span', undefined, 'activity-entry-meta');
      const time = element('time', shortDate.format(job.updated), 'meta');
      time.dateTime = new Date(job.updated).toISOString();
      info.append(statusBadge(statusLabel(job.status), job.status), time);
      pick.append(info);
      row.append(pick);
      return row;
    }));
    list.scrollTop = scroll;
    count.textContent = rows.length > 0 ? rows.length + (rows.length === 1 ? ' entry' : ' entries') :
      !ready ? 'Loading activity…' : jobs.length ? 'No matching activity.' : 'No activity yet.';
    const snapshot = JSON.stringify(active || null);
    if (snapshot !== detailSnapshot) {
      detailSnapshot = snapshot;
      detail.replaceChildren();
      if (active) {
        detail.append(element('h2', titleOf(active)));
        renderDetails(detail, active);
      }
    }
    detail.hidden = !active;
    columns.classList.toggle('activity-empty', !active);
    if (focused && document.activeElement === document.body) {
      const replacement = [...root.querySelectorAll('[data-focus]')].find(node => node.dataset.focus === focused);
      (replacement || search).focus({ preventScroll: true });
    }
  }

  search.addEventListener('input', () => render({ resetScroll: true }));
  filter.addEventListener('change', () => render({ resetScroll: true }));
  return {
    root,
    update(current, loaded) {
      jobs = current.slice().sort((a, b) => b.updated - a.updated);
      ready = loaded;
      render();
    },
  };
}

function settingsRows(title) {
  const section = element('section', undefined, 'workspace-surface settings-section');
  const rows = element('div', undefined, 'settings-rows');
  section.append(heading(title), rows);
  return { section, rows };
}

function setting(label, control) {
  const row = element('label', undefined, 'setting-row');
  row.append(element('span', label), control);
  return row;
}

function automationSettings(api, policy) {
  const { section, rows } = settingsRows('Automation');
  const form = element('form');
  const controls = [];
  const saved = { ...policy };
  const draft = { ...policy };
  const feedback = element('span', '', 'meta');
  feedback.setAttribute('role', 'status');
  feedback.tabIndex = -1;
  const save = element('button', 'Save changes', 'primary');
  save.type = 'submit';
  save.disabled = true;

  function change(key, value) {
    draft[key] = value;
    save.disabled = Object.keys(saved).every(field => saved[field] === draft[field]);
    feedback.textContent = save.disabled ? '' : 'Unsaved changes';
  }

  for (const [key, label] of [
    ['auto_rsvp', 'Reply to matching calendar conflicts'],
    ['auto_investigate', 'Start read-only investigations automatically'],
  ]) {
    const control = element('input');
    control.type = 'checkbox';
    control.checked = policy[key];
    control.addEventListener('change', () => change(key, control.checked));
    controls.push(control);
    form.append(setting(label, control));
  }
  const channel = element('select');
  channel.append(new Option('Start page', 'start_page'), new Option('Mock channel and start page', 'mock_channel'));
  channel.value = policy.notification;
  channel.addEventListener('change', () => change('notification', channel.value));
  controls.push(channel);
  form.append(setting('Notifications', channel));
  const footer = element('footer', undefined, 'settings-actions');
  footer.append(feedback, save);
  form.append(footer);
  form.addEventListener('submit', async event => {
    event.preventDefault();
    if (save.disabled) return;
    const focused = document.activeElement === save;
    save.disabled = true;
    for (const control of controls) control.disabled = true;
    try {
      await api('/settings', { method: 'PUT', body: draft });
      Object.assign(saved, draft);
      feedback.textContent = 'Changes saved.';
    } catch (error) {
      save.disabled = false;
      feedback.textContent = error.message;
    } finally {
      for (const control of controls) control.disabled = false;
      if (focused && form.isConnected && document.activeElement === document.body) {
        (save.disabled ? feedback : save).focus({ preventScroll: true });
      }
    }
  });
  rows.append(form);
  return section;
}

export function settingsPage({ api, values, account, names, report, refresh }) {
  const root = element('div', undefined, 'settings-page');
  root.append(automationSettings(api, values.policy));

  if (values.preferences.length) {
    const { section, rows } = settingsRows('Card preferences');
    for (const preference of values.preferences) {
      const row = element('div', undefined, 'setting-row setting-preference');
      const input = element('input');
      input.type = 'text';
      input.maxLength = 160;
      input.value = preference.label;
      input.dataset.focus = 'preference-' + preference.capability;
      const name = names[preference.capability] || preference.capability;
      const actions = element('div', undefined, 'row-actions');
      const suggested = preference.status === 'suggested';
      const save = async action => {
        const controls = [input, ...actions.querySelectorAll('button')];
        for (const control of controls) control.disabled = true;
        try {
          const body = action === 'accept' ? { action, label: input.value } : { action };
          await api('/preferences/' + preference.capability, { method: 'PUT', body });
          await refresh(input.dataset.focus);
        } catch (error) {
          if (row.isConnected) report(error.message);
        } finally {
          for (const control of controls) control.disabled = false;
        }
      };
      actions.append(
        button(suggested ? 'Use preference' : 'Save name', () => save('accept')),
        button(suggested ? 'Dismiss' : 'Remove', () => save(suggested ? 'dismiss' : 'remove'), 'quiet'),
      );
      row.append(setting(name, input), actions);
      rows.append(row);
    }
    root.append(section);
  }

  const models = settingsRows('Models');
  for (const [label, value] of [
    ['Responses', values.responses ? 'Connected' : 'Offline fixture'],
    ['Decisions', values.decisions ? (values.remote_drafts ? 'Drafts and events' : 'Events') : 'Offline fixture'],
  ]) {
    const row = element('div', undefined, 'setting-row');
    row.append(element('span', label), element('span', value, 'meta'));
    models.rows.append(row);
  }
  root.append(models.section);

  if (account.can_sign_out) {
    const profile = settingsRows('Account');
    const row = element('div', undefined, 'setting-row');
    const signOut = button('Sign out', async () => {
      signOut.disabled = true;
      try {
        await api('/operator/logout', { method: 'POST' });
        sessionStorage.removeItem('rexy-operator');
        location.assign('/');
      } catch (error) {
        if (row.isConnected) report(error.message);
        signOut.disabled = false;
      }
    });
    row.append(element('span', account.profile), signOut);
    profile.rows.append(row);
    root.append(profile.section);
  }
  return root;
}
