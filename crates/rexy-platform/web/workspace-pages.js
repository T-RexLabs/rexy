import { button, element, icon, searchField, sectionMark, statusBadge } from './ui.js';

const shortDate = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });

export function needsAttention(job) {
  return ['needs_confirmation', 'needs_review', 'failed'].includes(job.status);
}

function heading(title) {
  const header = element('header', undefined, 'workspace-surface-heading');
  header.append(element('h2', title));
  return header;
}

export function workspaceIndex({ entries, current, workflowDraft }) {
  const root = element('section', undefined, 'workspace-surface directory');
  const header = heading(workflowDraft ? 'Choose a workspace for this draft' : 'Shared workspaces');
  const search = searchField('Search workspaces');
  const list = element('ul', undefined, 'section-links');
  const empty = element('p', undefined, 'workspace-pane meta');
  const sorted = entries.slice().sort((a, b) => a.name.localeCompare(b.name));

  function render() {
    const query = search.value.trim().toLocaleLowerCase();
    const matches = sorted.filter(entry => entry.name.toLocaleLowerCase().includes(query));
    list.replaceChildren(...matches.map(entry => {
      const row = element('li');
      const link = element('a', undefined, 'directory-row');
      link.href = entry.path + (workflowDraft ? '?view=home' : '');
      const name = element('span', entry.name, 'directory-name');
      if (entry.path === current) name.append(element('span', 'Current workspace', 'meta'));
      link.append(sectionMark('harbor'), name);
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

  if (entries.length && (!workflowDraft || entries.length > 5)) header.append(search);
  search.addEventListener('input', render);
  root.append(header, list, empty);
  render();
  return root;
}

function overviewList(title, action, open) {
  const section = element('section', undefined, 'overview-section');
  const header = heading(title);
  const control = action ? button(action, open, 'quiet') : undefined;
  if (control) header.append(control);
  const list = element('ul', undefined, 'section-links');
  const message = element('p', undefined, 'overview-message meta');
  section.append(header, list, message);
  return {
    section, list, message, control,
    update(rows, text) {
      list.replaceChildren(...rows);
      message.textContent = text;
      message.hidden = rows.length > 0;
    },
  };
}

function overviewRow(title, action, summary, badge) {
  const row = element('li');
  const item = button('', action, 'overview-row');
  const label = element('span', undefined, 'overview-row-label');
  label.append(element('strong', title));
  if (summary) label.append(summary);
  item.append(label);
  if (badge) item.append(badge);
  row.append(item);
  return row;
}

export function workspaceOverview({ openActivity, openWorkflow, openConnections, titleOf, statusLabel, isPending, connectionCaption }) {
  const queue = overviewList('Activity queue', 'View activity', () => openActivity());
  const discussions = overviewList('Recent discussions');
  const workflows = overviewList('Workflows', 'View workflows', () => openWorkflow());
  const connections = overviewList('Connections', 'View connections', openConnections);
  const root = element('div', undefined, 'workspace-overview');
  const work = element('div', undefined, 'overview-column');
  const resources = element('div', undefined, 'overview-column overview-resources');
  work.append(queue.section, discussions.section);
  resources.append(workflows.section, connections.section);
  root.append(work, resources);
  let queueSnapshot;

  return {
    root,
    discussionList: discussions.list,
    discussionMessage: discussions.message,
    updateQueue(jobs) {
      const active = jobs?.filter(job => needsAttention(job) || isPending(job))
        .sort((a, b) => Number(needsAttention(b)) - Number(needsAttention(a)) || b.updated - a.updated).slice(0, 4);
      const snapshot = active ? JSON.stringify(active.map(job => [job.key, titleOf(job), job.status, job.updated])) :
        jobs === undefined ? 'loading' : 'unavailable';
      if (snapshot === queueSnapshot) return;
      queueSnapshot = snapshot;
      const focused = queue.list.contains(document.activeElement) ? document.activeElement.dataset.job : undefined;
      const rows = active?.map(job => {
        const time = element('time', shortDate.format(job.updated), 'meta');
        time.dateTime = new Date(job.updated).toISOString();
        const row = overviewRow(titleOf(job), () => openActivity(job.key), time, statusBadge(statusLabel(job.status), job.status));
        row.firstElementChild.dataset.job = job.key;
        return row;
      }) || [];
      queue.update(rows, jobs === undefined ? 'Loading activity…' : jobs === null
        ? 'Activity is unavailable.' : 'No activity in progress or needing review.');
      if (focused && document.activeElement === document.body) {
        const replacement = rows.find(row => row.firstElementChild.dataset.job === focused)?.firstElementChild;
        (replacement || queue.control).focus({ preventScroll: true });
      }
    },
    updateWorkflows(entries) {
      const rows = entries?.slice(0, 3).map(workflow => overviewRow(
        workflow.definition.title, () => openWorkflow(workflow.id),
        element('span', 'Draft v' + workflow.draft_revision, 'meta'),
        workflow.published_revision && statusBadge('Published v' + workflow.published_revision, 'completed'),
      )) || [];
      workflows.update(rows, entries === undefined ? 'Loading workflows…' : entries === null
        ? 'Workflows are unavailable.' : 'No workflows yet. Ask Rexy to draft one for this workspace.');
    },
    updateConnections(connection) {
      if (!connection) {
        connections.update([], connection === undefined ? 'Loading connections…' : 'Connections are unavailable.');
        return;
      }
      const active = connection.resources.filter(resource => resource.active);
      const summary = element('span', connectionCaption(connection), 'meta');
      const grants = element('span', active.length === 0 ? 'No active repository grants' :
        active.length === 1 ? active[0].repository : active.length + ' repositories with active grants', 'meta');
      const info = element('span', undefined, 'overview-connection-info');
      info.append(summary, grants);
      connections.update([overviewRow('GitHub', openConnections, info, statusBadge(
        connection.available ? 'Connected' : 'Unavailable', connection.available ? 'completed' : 'needs_review',
      ))]);
    },
  };
}

export function activityPage({ titleOf, statusLabel, isPending, renderDetails, report, openImprovements }) {
  const root = element('section', undefined, 'workspace-surface activity-page');
  const tools = element('header', undefined, 'workspace-surface-heading activity-tools');
  const search = searchField('Search activity');
  const filter = element('fieldset', undefined, 'activity-filters');
  filter.append(element('legend', 'Filter activity', 'visually-hidden'));
  const filters = {
    all: () => true,
    attention: needsAttention,
    running: isPending,
    finished: job => !isPending(job) && !needsAttention(job),
  };
  for (const [value, label] of [['all', 'All'], ['attention', 'Needs attention'], ['running', 'In progress'], ['finished', 'Finished']]) {
    const option = element('label', undefined, 'activity-filter');
    const control = element('input', undefined, 'visually-hidden');
    control.type = 'radio';
    control.name = 'activity-status';
    control.value = value;
    control.checked = value === 'all';
    option.append(control, element('span', label));
    filter.append(option);
  }
  tools.append(filter, search);
  if (openImprovements) tools.append(button('Improvements', openImprovements, 'secondary'));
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

  function entryMeta(job) {
    const info = element('span', undefined, 'activity-entry-meta');
    const time = element('time', shortDate.format(job.updated), 'meta');
    time.dateTime = new Date(job.updated).toISOString();
    info.append(statusBadge(statusLabel(job.status), job.status), time);
    return info;
  }

  function render({ resetScroll = false } = {}) {
    const query = search.value.trim().toLocaleLowerCase();
    const matchesStatus = filters[filter.querySelector('input:checked').value];
    const rows = jobs.filter(job => matchesStatus(job) && titleOf(job).toLocaleLowerCase().includes(query));
    const active = rows.find(job => job.key === selected) || rows[0];
    if (ready) selected = active?.key;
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
      pick.append(entryMeta(job));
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
        const header = element('header', undefined, 'activity-receipt-heading');
        const identity = element('div', undefined, 'marked-heading');
        identity.append(sectionMark('records'), element('h2', titleOf(active)));
        header.append(identity, entryMeta(active));
        detail.append(header);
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
    select(key) {
      search.value = '';
      filter.querySelector('input').checked = true;
      selected = key;
      detailSnapshot = undefined;
      list.scrollTop = 0;
    },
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

function appearanceSettings() {
  const { section, rows } = settingsRows('Appearance');
  const scope = document.documentElement.dataset.appearance || 'system';
  const choices = element('fieldset', undefined, 'theme-options');
  choices.append(element('legend', 'Color scheme', 'visually-hidden'));
  for (const [value, label] of [['system', 'System'], ['day', 'Day'], ['night', 'Night']]) {
    const option = element('label', undefined, 'theme-option');
    const control = element('input', undefined, 'visually-hidden');
    control.type = 'radio';
    control.name = 'appearance';
    control.value = value;
    control.checked = value === scope;
    control.dataset.appearanceChoice = '';
    const body = element('span', undefined, 'theme-choice');
    const preview = element('span', undefined, 'theme-preview');
    preview.setAttribute('aria-hidden', 'true');
    for (const palette of value === 'system' ? ['day', 'night'] : [value]) {
      const sample = element('span', undefined, 'theme-sample');
      sample.dataset.palette = palette;
      preview.append(sample);
    }
    const caption = element('span', label, 'theme-label');
    caption.append(icon('check'));
    body.append(preview, caption);
    option.append(control, body);
    choices.append(option);
  }
  rows.append(choices, element('p', 'Applies across workspaces in this browser.', 'theme-scope meta'));
  return section;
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
  root.append(appearanceSettings(), automationSettings(api, values.policy));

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

export function improvementPage({ initial, save, openActivity }) {
  const root = element('section', undefined, 'workspace-surface improvement-review');
  const header = heading('Improvements');
  header.append(button('Back to activity', openActivity, 'secondary'));
  const content = element('div', undefined, 'workspace-pane improvement-content');
  const notice = element('p', '', 'meta');
  notice.setAttribute('role', 'status');
  root.append(header, content, notice);
  let review = initial;
  let selected = review.trials[0]?.id;

  function revision(value) {
    return value === review.candidate ? 'Document lookup' : 'First matching card';
  }

  function run(action, trial) {
    const controls = [...content.querySelectorAll('button, select')];
    controls.forEach(control => { control.disabled = true; });
    notice.textContent = action === 'compare' ? 'Comparing seeded requests…' : 'Saving decision…';
    save({ action, generation: review.generation, ...(trial ? { trial } : {}) }).then(result => {
      review = result;
      if (action === 'compare') selected = review.trials[0]?.id;
      render();
      notice.textContent = {
        compare: 'Comparison saved.', activate: 'Document lookup is active in this workspace.',
        rollback: 'First matching card is active in this workspace.',
      }[action];
      const focus = action === 'compare' ? content.querySelector('h3') : content.querySelector('[data-improvement-action]');
      focus?.focus({ preventScroll: true });
    }).catch(error => {
      render();
      notice.textContent = error.message;
      content.querySelector('[data-improvement-action], select')?.focus({ preventScroll: true });
    });
  }

  function resultLabel(value) {
    return { pass: 'Pass', fail: 'Fail', needs_review: 'Needs review' }[value] || value;
  }

  function cell(runResult, evidence) {
    const item = element('td');
    const chosen = evidence.records.find(record => record.kind === 'selected_route');
    item.append(statusBadge(resultLabel(runResult.verdict), runResult.verdict === 'pass' ? 'completed' : 'needs_review'));
    item.append(element('span', chosen?.detail || '—', 'meta'));
    return item;
  }

  function render() {
    content.replaceChildren();
    const active = review.active === review.candidate;
    const trial = review.trials.find(entry => entry.id === selected);
    const isCurrent = trial?.report.identity?.generation === review.generation;
    const canActivate = trial?.report.eligible && isCurrent && !active;
    const info = element('div', undefined, 'improvement-summary');
    const title = element('div');
    const proposal = element('h3', 'Route document lookups to Documents');
    proposal.tabIndex = -1;
    title.append(proposal);
    title.append(element('p', 'Active revision · ' + revision(review.active), 'meta'));
    info.append(title);
    let primary;
    if (active) {
      primary = button('Roll back', () => run('rollback'), 'secondary');
    } else if (canActivate) {
      primary = button('Activate revision', () => run('activate', trial.id), 'primary');
    } else {
      primary = button('Run comparison', () => run('compare'), 'primary');
    }
    primary.dataset.improvementAction = '';
    info.append(primary);
    content.append(info);
    const changes = element('div', undefined, 'improvement-changes');
    for (const line of (trial?.report.diff || review.diff).split('\n')) changes.append(element('p', line));
    content.append(changes);

    const results = element('section', undefined, 'improvement-results');
    const resultsHeading = element('div', undefined, 'improvement-summary');
    const resultsTitle = element('div');
    resultsTitle.append(element('h3', 'Simulated comparisons'), element('p', 'Seed ' + review.seed + ' · Deterministic routing · 0 connector calls · 0 model calls', 'meta'));
    resultsHeading.append(resultsTitle);
    results.append(resultsHeading);
    if (!trial) {
      results.append(element('p', 'Run a comparison to see how both revisions handle the same requests.', 'meta'));
    } else {
      const field = element('label', 'Comparison', 'improvement-trial-select');
      const picker = element('select');
      for (const entry of review.trials) {
        const option = element('option', 'Run #' + entry.id);
        option.value = entry.id;
        option.selected = entry.id === selected;
        picker.append(option);
      }
      picker.addEventListener('change', () => {
        selected = Number(picker.value);
        render();
        content.querySelector('select')?.focus({ preventScroll: true });
      });
      field.append(picker);
      resultsHeading.append(field);
      const status = active ? 'Revision active' : !isCurrent ? 'Earlier revision' : trial.report.eligible ? 'Ready for review' : 'Checks failed';
      results.append(element('p', status, 'meta'));

      const scroll = element('div', undefined, 'improvement-table');
      const table = element('table');
      const columns = element('tr');
      for (const label of ['Fixture and request', 'Expected route', 'Baseline', 'Candidate']) {
        const column = element('th', label);
        column.scope = 'col';
        columns.append(column);
      }
      const head = element('thead');
      head.append(columns);
      const body = element('tbody');
      for (const sample of trial.report.cases) {
        const row = element('tr');
        const fixture = element('th', sample.name);
        fixture.scope = 'row';
        const records = sample.baseline_evidence.records;
        fixture.append(element('span', records.find(record => record.kind === 'seeded_request')?.detail, 'meta'));
        const expected = records.find(record => record.kind === 'expected_route')?.detail;
        row.append(fixture, element('td', expected, 'meta'),
          cell(sample.comparison.baseline, sample.baseline_evidence),
          cell(sample.comparison.candidate, sample.candidate_evidence));
        body.append(row);
      }
      table.append(head, body);
      scroll.append(table);
      results.append(scroll);
      const evidence = element('p', 'Fixture digest ' + trial.report.identity.suite, 'meta improvement-evidence');
      results.append(evidence);
    }
    content.append(results);
    if (review.decisions.length) {
      const history = element('section', undefined, 'improvement-results');
      history.append(element('h3', 'Decisions'));
      const list = element('ul', undefined, 'section-links');
      for (const decision of review.decisions) {
        const verb = decision.trial ? 'Activated ' : 'Restored ';
        const source = decision.trial ? ' · Run #' + decision.trial : '';
        const item = element('li', verb + revision(decision.active) + ' · Generation ' + decision.generation + source, 'meta');
        list.append(item);
      }
      history.append(list);
      content.append(history);
    }
  }

  render();
  return root;
}
