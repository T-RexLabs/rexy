const labels = {
  read_failed_checks: 'Read failed checks',
  when_checks_fail: 'Check for failures',
  publish_summary: 'Publish summary',
  wait_for_approval: 'Wait for approval',
  notify_shared_channel: 'Notify mock channel',
};

const triggers = { manual: 'Manual', webhook: 'Signed webhook' };
const statusLabel = status => status === 'waiting' ? 'waiting for approval' : status.replaceAll('_', ' ');
const activeRun = status => ['queued', 'running', 'waiting'].includes(status);

function edges(step) {
  if (step.action.type === 'when_checks_fail') {
    return [[step.action.on_failure, 'Failures found'], [step.action.on_clear, 'No failures']];
  }
  return step.next ? [[step.next, step.id]] : [];
}

export function workflowBuilder({ api, element, button, drawer, content, showDrawer, report, checkResult, workspacePath }) {
  let active;

  function visible(state) {
    return drawer.open && active === state && state.root.isConnected;
  }

  async function list() {
    showDrawer('Workflows');
    const host = element('div', undefined, 'workflow-list');
    content.append(host);
    try {
      const entries = await api('/workflows');
      if (!host.isConnected || !drawer.open) return;
      if (!entries.length) host.append(element('p', 'Ask Rexy to draft a workflow from Home.', 'meta'));
      for (const workflow of entries) {
        const item = button(workflow.definition.title, () => open(workflow.id), 'workflow-list-item');
        item.append(element('span', workflow.published_revision ? 'Published v' + workflow.published_revision : 'Draft', 'meta'));
        host.append(item);
      }
    } catch (error) {
      if (host.isConnected && drawer.open) report(error.message);
    }
  }

  async function open(id) {
    showDrawer('Workflow builder');
    drawer.classList.add('workflow-drawer');
    const root = element('div', undefined, 'workflow-builder');
    content.append(root);
    const state = { root, shared: Boolean(workspacePath), followLatest: true };
    active = state;
    try {
      const [workflow, connection, runs] = await Promise.all([
        api('/workflows/' + id), api('/connections'), api('/workflows/' + id + '/runs'),
      ]);
      if (!visible(state)) return;
      Object.assign(state, {
        workflow, draft: structuredClone(workflow.definition), selected: workflow.definition.steps[0].id,
        repositories: connection.resources.filter(resource => resource.active), runs,
      });
      if (runs[0]) {
        state.run = await api('/workflow-runs/' + runs[0].id);
        applyReceipt(state, state.run);
      }
      if (!visible(state)) return;
      render(state);
      poll(state);
    } catch (error) {
      if (visible(state)) report(error.message);
    }
  }

  function graph(state, definition = state.draft, readOnly = false) {
    const canvas = element('div', undefined, 'workflow-graph');
    canvas.setAttribute('aria-label', 'Workflow graph');
    const columns = [];
    const levels = new Map();
    const incoming = new Map();
    for (const step of definition.steps) {
      const level = levels.get(step.id) || 0;
      columns[level] ??= element('div', undefined, 'workflow-column');
      const node = readOnly ? element('div', labels[step.action.type], 'workflow-node') : button(labels[step.action.type], () => {
        state.selected = step.id;
        render(state);
        state.root.querySelector('[aria-pressed="true"]')?.focus();
      }, 'workflow-node');
      if (!readOnly) node.setAttribute('aria-pressed', String(state.selected === step.id));
      else if (state.run.steps.some(entry => entry.id === step.id)) node.classList.add('workflow-visited');
      if (incoming.has(step.id)) node.prepend(element('span', incoming.get(step.id).join(' · '), 'workflow-edge'));
      node.append(element('span', step.action.repository || step.action.heading || step.id, 'meta'));
      columns[level].append(node);
      for (const [target, route] of edges(step)) {
        levels.set(target, Math.max(levels.get(target) || 0, level + 1));
        incoming.set(target, [...incoming.get(target) || [], route]);
      }
    }
    canvas.append(...columns.filter(Boolean));
    return canvas;
  }

  function field(label, control) {
    const wrapper = element('label', undefined, 'workflow-field');
    wrapper.append(element('span', label), control);
    return wrapper;
  }

  function input(state, target, key, options) {
    const control = element(options ? 'select' : 'input');
    if (options) {
      const choices = [...options];
      if (target[key] && !choices.includes(target[key])) choices.unshift(target[key]);
      for (const value of choices) {
        const option = element('option', key === 'trigger' ? triggers[value] : value || 'Select a repository');
        option.value = value;
        control.append(option);
      }
    }
    control.value = target[key] || '';
    control.addEventListener(options ? 'change' : 'input', () => {
      target[key] = control.value || (['repository', 'branch', 'next'].includes(key) ? null : '');
      state.dirty = true;
    });
    return control;
  }

  function inspector(state) {
    const panel = element('section', undefined, 'workflow-inspector');
    const index = state.draft.steps.findIndex(step => step.id === state.selected);
    const step = state.draft.steps[index];
    const action = step.action;
    const following = state.draft.steps.slice(index + 1).map(item => item.id);
    const reads = state.draft.steps.slice(0, index).filter(item => item.action.type === 'read_failed_checks').map(item => item.id);
    panel.append(element('h3', labels[action.type]));
    if (action.type === 'read_failed_checks') {
      panel.append(
        field('Repository', input(state, action, 'repository', ['', ...state.repositories.map(resource => resource.repository)])),
        field('Branch', input(state, action, 'branch')),
        field('Next step', input(state, step, 'next', following)),
      );
    } else if (action.type === 'wait_for_approval') {
      panel.append(field('Next step', input(state, step, 'next', following)));
    } else {
      panel.append(field('Check result from', input(state, action, 'from', reads)));
      if (action.type === 'when_checks_fail') {
        panel.append(
          field('Failures found', input(state, action, 'on_failure', following)),
          field('No failures', input(state, action, 'on_clear', following)),
        );
      } else if (action.type === 'notify_shared_channel') {
        panel.append(field('Next step', input(state, step, 'next', following)));
      } else {
        panel.append(field('Heading', input(state, action, 'heading')));
        if (state.shared && state.draft.steps.length <= 22) {
          panel.append(button('Add approval and notification', () => insertNotification(state, index)));
        }
      }
    }
    return panel;
  }

  function insertNotification(state, index) {
    const steps = state.draft.steps;
    const summary = steps[index];
    const unique = name => {
      let suffix = 1;
      while (steps.some(step => step.id === name + suffix)) suffix++;
      return name + suffix;
    };
    const approval = unique('approve-');
    const notification = unique('notify-');
    for (const previous of steps.slice(0, index)) {
      if (previous.next === summary.id) previous.next = approval;
      if (previous.action.on_failure === summary.id) previous.action.on_failure = approval;
      if (previous.action.on_clear === summary.id) previous.action.on_clear = approval;
    }
    steps.splice(index, 0,
      { id: approval, action: { type: 'wait_for_approval' }, next: notification },
      { id: notification, action: { type: 'notify_shared_channel', from: summary.action.from }, next: summary.id },
    );
    state.selected = approval;
    state.dirty = true;
    render(state);
    state.root.querySelector('[aria-pressed="true"]')?.focus();
  }

  async function save(state) {
    if (!state.dirty) return;
    state.workflow = await api('/workflows/' + state.workflow.id, {
      method: 'PUT', body: { revision: state.workflow.draft_revision, definition: state.draft },
    });
    state.draft = structuredClone(state.workflow.definition);
    state.dirty = false;
  }

  async function begin(state, mode) {
    state.runSelection = (state.runSelection || 0) + 1;
    if (mode === 'test') await save(state);
    const revision = mode === 'test' ? state.workflow.draft_revision : state.workflow.published_revision;
    state.run = await api('/workflows/' + state.workflow.id + '/runs', { method: 'POST', body: { mode, revision } });
    state.followLatest = false;
    applyReceipt(state, state.run);
    state.openResult = undefined;
    state.runGraphOpen = false;
    poll(state);
  }

  function applyReceipt(state, run) {
    const { id, revision, mode, status, created } = run;
    const receipt = { id, revision, mode, status, created };
    const index = state.runs.findIndex(item => item.id === run.id);
    if (index < 0) state.runs.unshift(receipt);
    else state.runs[index] = receipt;
  }

  async function selectRun(state, id) {
    if (state.busy) return;
    state.followLatest = false;
    const request = (state.runSelection || 0) + 1;
    state.runSelection = request;
    try {
      const run = await api('/workflow-runs/' + id);
      if (state.runSelection !== request || !visible(state)) return;
      state.run = run;
      applyReceipt(state, run);
      state.openResult = undefined;
      state.runGraphOpen = false;
      renderRun(state);
      poll(state);
    } catch (error) {
      if (visible(state)) report(error.message);
    }
  }

  function writeButton(state, label, operation, className) {
    const control = button(label, () => write(state, operation, control), className);
    control.dataset.writeAction = label;
    return control;
  }

  async function write(state, operation, control) {
    if (state.busy) return;
    const focused = document.activeElement === control;
    state.busy = true;
    for (const field of state.root.querySelectorAll('button, input, select')) field.disabled = true;
    try {
      report();
      await operation();
    } catch (error) {
      if (visible(state)) report(error.message);
    } finally {
      state.busy = false;
      if (visible(state)) {
        const restore = focused && [control, document.body].includes(document.activeElement);
        render(state);
        if (restore) {
          const replacement = [...state.root.querySelectorAll('[data-write-action]')]
            .find(node => node.dataset.writeAction === control.dataset.writeAction);
          if (replacement) replacement.focus({ preventScroll: true });
          else state.root.querySelector('[data-run-focus="run-picker"]')?.focus();
        }
      }
    }
  }

  async function poll(state) {
    clearTimeout(state.timer);
    if (!visible(state)) return;
    const request = (state.pollRequest || 0) + 1;
    state.pollRequest = request;
    const selection = state.runSelection;
    const current = () => visible(state) && request === state.pollRequest;
    try {
      if (state.busy) return;
      const receipts = await api('/workflows/' + state.workflow.id + '/runs');
      if (!current() || state.busy || selection !== state.runSelection) return;
      const selected = state.run;
      // Keep an active run in view unless the user chooses another one.
      const useNewest = state.followLatest && !activeRun(selected?.status);
      const next = useNewest ? receipts[0] : receipts.find(run => run.id === selected?.id);
      const waitingCheck = next?.status === 'waiting' && Date.now() - (state.checkedRunAt || 0) >= 10000;
      const refresh = next && (next.id !== selected?.id || next.status !== selected?.status ||
        (activeRun(next.status) && next.status !== 'waiting') || waitingCheck);
      const run = refresh ? await api('/workflow-runs/' + next.id) : selected;
      if (!current() || state.busy || selection !== state.runSelection) return;
      if (refresh) state.checkedRunAt = Date.now();
      const previousReceipts = JSON.stringify(state.runs);
      state.runs = receipts;
      if (run) applyReceipt(state, run);
      const runChanged = JSON.stringify(run) !== JSON.stringify(selected);
      if (runChanged || JSON.stringify(state.runs) !== previousReceipts) {
        if (run?.id !== selected?.id) {
          state.openResult = undefined;
          state.runGraphOpen = false;
        }
        state.run = run;
        renderRun(state);
      }
    } catch (error) {
      if (current()) report(error.message);
    } finally {
      if (current()) {
        const delay = ['queued', 'running'].includes(state.run?.status) ? 400 : 2000;
        state.timer = setTimeout(() => poll(state), delay);
      }
    }
  }

  function renderRun(state) {
    const trace = state.root.querySelector('.workflow-run');
    const focused = trace.contains(document.activeElement) ? document.activeElement.dataset.runFocus : undefined;
    trace.replaceChildren();
    if (!state.run) return;
    const run = state.run;
    trace.append(element('h3', 'Run timeline'), element('p', 'Version ' + run.revision + ' · ' + statusLabel(run.status), 'meta'));
    const picker = element('select');
    picker.disabled = state.busy;
    picker.dataset.runFocus = 'run-picker';
    for (const [index, item] of state.runs.entries()) {
      const date = new Date(item.created).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'medium' });
      const label = (item.mode === 'test' ? 'Test' : 'Published') + ' v' + item.revision + ' · ' + statusLabel(item.status) + ' · ' + date;
      const sameTime = state.runs.some((other, position) =>
        position !== index && Math.floor(other.created / 1000) === Math.floor(item.created / 1000));
      const option = element('option', sameTime ? label + ' (#' + (state.runs.length - index) + ')' : label);
      option.value = item.id;
      picker.append(option);
    }
    picker.value = run.id;
    picker.addEventListener('change', () => selectRun(state, picker.value));
    trace.append(field('Run', picker));
    const snapshot = element('details', undefined, 'workflow-snapshot');
    snapshot.open = Boolean(state.runGraphOpen);
    snapshot.addEventListener('toggle', () => { state.runGraphOpen = snapshot.open; });
    const graphLabel = element('summary', 'View the graph that ran');
    graphLabel.dataset.runFocus = 'run-graph';
    snapshot.append(graphLabel, graph(state, run.definition, true));
    trace.append(snapshot);
    const list = element('ol', undefined, 'work-events');
    for (const step of run.steps) {
      const node = run.definition.steps.find(item => item.id === step.id);
      const row = element('li', undefined, 'timeline-event');
      row.append(element('span', step.heading || labels[node.action.type] + (step.branch ? ' → ' + step.branch : '')));
      if (step.detail) row.append(element('span', step.detail, 'meta'));
      if (step.proof) row.append(element('code', step.proof, 'workflow-proof'));
      if (step.result) {
        const artifact = button('View result', async () => {
        try {
          const result = await api('/checks/failed/' + step.result);
          if (!visible(state) || state.run.id !== run.id) return;
          state.openResult = { id: step.id, data: result, heading: step.heading };
          renderRun(state);
        } catch (error) {
          if (visible(state)) report(error.message);
        }
        }, 'source-link');
        artifact.dataset.runFocus = 'result-' + step.id;
        row.append(artifact);
      }
      list.append(row);
    }
    trace.append(list);
    if (run.detail) trace.append(element('p', run.detail, 'meta'));
    if (run.waiting_step && run.steps.some(step => step.id === run.waiting_step)) {
      const approval = writeButton(state, 'Approve and resume', async () => {
        try {
          await api('/workflow-runs/' + run.id + '/approve', { method: 'POST', body: { step: run.waiting_step } });
        } finally {
          state.run = await api('/workflow-runs/' + run.id);
          applyReceipt(state, state.run);
          poll(state);
        }
      }, 'primary');
      approval.dataset.runFocus = 'approve';
      trace.append(approval);
    }
    if (state.openResult && run.steps.some(step => step.id === state.openResult.id && step.result)) {
      const output = checkResult(state.openResult.data);
      if (state.openResult.heading) output.querySelector('h3').textContent = state.openResult.heading;
      trace.append(output);
    }
    if (focused) {
      const replacement = [...trace.querySelectorAll('[data-run-focus]')]
        .find(node => node.dataset.runFocus === focused);
      if (replacement) replacement.focus({ preventScroll: true });
      else picker.focus();
    }
  }

  function render(state) {
    const head = element('header', undefined, 'workflow-toolbar');
    const name = element('div');
    const version = 'Draft v' + state.workflow.draft_revision + (state.workflow.published_revision ? ' · Published v' + state.workflow.published_revision : '');
    name.append(
      field('Workflow name', input(state, state.draft, 'title')),
      field('Trigger', input(state, state.draft, 'trigger', Object.keys(triggers))),
      element('p', version, 'meta'),
    );
    const actions = element('div', undefined, 'row-actions');
    actions.append(
      writeButton(state, 'Save draft', () => save(state)),
      writeButton(state, 'Test draft', () => begin(state, 'test')),
      writeButton(state, 'Publish', async () => {
        await save(state);
        state.workflow = await api('/workflows/' + state.workflow.id + '/publish', {
          method: 'POST', body: { revision: state.workflow.draft_revision },
        });
      }, 'primary'),
    );
    if (state.workflow.published_trigger === 'manual') actions.append(writeButton(state, 'Run published', () => begin(state, 'published')));
    head.append(name, actions);
    const editor = element('div', undefined, 'workflow-editor');
    editor.append(graph(state), inspector(state));
    state.root.replaceChildren(head);
    if (state.workflow.published_trigger === 'webhook') {
      const endpoint = element('div', undefined, 'workflow-endpoint');
      endpoint.append(element('span', 'Published webhook', 'meta'), element('code', location.origin + workspacePath + '/hooks/workflow/' + state.workflow.id));
      state.root.append(endpoint);
    }
    state.root.append(editor, element('section', undefined, 'workflow-run'));
    renderRun(state);
  }

  return { list, open };
}
