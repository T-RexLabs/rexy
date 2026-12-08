import { icon, searchField, sectionMark } from './ui.js';

const labels = {
  read_failed_checks: 'Read failed checks',
  when_checks_fail: 'Check for failures',
  publish_summary: 'Publish summary',
  wait_for_approval: 'Wait for approval',
  notify_shared_channel: 'Notify mock channel',
};

const triggers = { manual: 'Manual', webhook: 'Signed webhook' };
const runStatuses = {
  queued: 'Queued', running: 'Running', waiting: 'Waiting for approval',
  completed: 'Complete', failed: 'Failed', needs_review: 'Needs review',
};
const statusLabel = status => runStatuses[status] || status.replaceAll('_', ' ');
const activeRun = status => ['queued', 'running', 'waiting'].includes(status);

function edges(step) {
  if (step.action.type === 'when_checks_fail') {
    return [[step.action.on_failure, 'Failures found'], [step.action.on_clear, 'No failures']];
  }
  return step.next ? [[step.next, 'Next']] : [];
}

export function workflowBuilder({ api, element, button, statusBadge, content, report, checkResult, workspacePath, setTitle, openWorkflow, askRexy }) {
  const unsaved = new Map();

  function visible(state) {
    return state.currentVisit() && state.root.isConnected;
  }

  async function list(currentVisit) {
    const loading = content.firstElementChild;
    const entries = await api('/workflows');
    if (!currentVisit() || !loading.isConnected) {
      return;
    }
    if (!entries.length) {
      const empty = element('section', undefined, 'workspace-empty workflow-empty');
      const title = element('div', undefined, 'marked-heading');
      title.append(sectionMark('workflows'), element('h2', 'No workflows yet'));
      empty.append(
        title, element('p', 'Ask Rexy to draft a reusable workflow for this workspace.', 'meta'),
        button('Ask Rexy', askRexy, 'primary'),
      );
      content.replaceChildren(empty);
      return;
    }
    const root = element('section', undefined, 'workspace-surface workflow-catalog');
    const header = element('header', undefined, 'workspace-surface-heading workflow-catalog-heading');
    const search = searchField('Search workflows');
    const count = element('p', undefined, 'meta');
    count.setAttribute('role', 'status');
    header.append(count, search);
    const host = element('ul', undefined, 'workflow-list section-links');
    host.setAttribute('aria-label', 'Saved workflows');
    function renderList() {
      const query = search.value.trim().toLocaleLowerCase();
      const workflows = entries.filter(workflow => workflow.definition.title.toLocaleLowerCase().includes(query));
      count.textContent = workflows.length ? workflows.length + (workflows.length === 1 ? ' workflow' : ' workflows') : 'No matching workflows.';
      host.replaceChildren(...workflows.map(workflow => {
        const row = element('li');
        const item = button('', () => openWorkflow(workflow.id), 'workflow-list-item');
        const name = element('span', undefined, 'workflow-list-name');
        name.append(element('strong', workflow.definition.title),
          element('span', 'Draft v' + workflow.draft_revision + ' · ' + triggers[workflow.definition.trigger], 'meta'));
        item.append(sectionMark('workflows'), name);
        if (workflow.published_revision) item.append(statusBadge('Published v' + workflow.published_revision, 'completed'));
        item.append(icon('chevron-right'));
        row.append(item);
        return row;
      }));
    }
    search.addEventListener('input', renderList);
    root.append(header, host);
    renderList();
    content.replaceChildren(root);
  }

  async function open(id, currentVisit) {
    const target = '/workflows/' + encodeURIComponent(id);
    const root = element('div', undefined, 'workflow-builder');
    root.append(...content.childNodes);
    content.replaceChildren(root);
    const [workflow, connection, runs] = await Promise.all([
      api(target), api('/connections'), api(target + '/runs'),
    ]);
    if (!currentVisit() || !root.isConnected) {
      return;
    }
    const saved = unsaved.get(workflow.id);
    const current = saved?.revision === workflow.draft_revision ? saved : undefined;
    if (saved && !current) {
      unsaved.delete(workflow.id);
      report('The saved draft changed elsewhere. The latest version is open.');
    }
    const state = {
      root, currentVisit, shared: Boolean(workspacePath), followLatest: true, panel: 'builder',
      workflow, draft: structuredClone(current?.draft || workflow.definition),
      selected: current?.selected || workflow.definition.steps[0].id, dirty: Boolean(current),
      repositories: connection.resources.filter(resource => resource.active), runs,
    };
    if (runs[0]) {
      state.run = await api('/workflow-runs/' + runs[0].id);
      applyReceipt(state, state.run);
    }
    if (!visible(state)) return;
    render(state);
    poll(state);
  }

  function graph(state, definition = state.draft, readOnly = false) {
    const viewport = element('div', undefined, 'workflow-graph');
    viewport.setAttribute('role', 'region');
    viewport.setAttribute('aria-label', 'Workflow graph');
    viewport.tabIndex = 0;
    const map = element('div', undefined, 'workflow-map');
    const columns = [];
    const levels = new Map();
    const nodes = new Map();
    const numbers = new Map(definition.steps.map((step, index) => [step.id, index + 1]));
    const visited = new Set(readOnly ? state.run.steps.map(step => step.id) : []);
    for (const [index, step] of definition.steps.entries()) {
      const level = levels.get(step.id) || 0;
      columns[level] ??= element('ol', undefined, 'workflow-column');
      const row = element('li');
      const node = readOnly ? element('div', undefined, 'workflow-node') : button('', () => selectStep(state, step.id), 'workflow-node');
      const title = element('span', undefined, 'workflow-node-title');
      title.append(element('span', String(index + 1), 'workflow-node-number'), element('span', labels[step.action.type]));
      node.append(title);
      if (readOnly && visited.has(step.id)) node.classList.add('workflow-visited');
      if (!readOnly) {
        node.setAttribute('aria-pressed', String(state.selected === step.id));
        node.dataset.step = step.id;
      }
      const detail = step.action.repository || step.action.heading;
      if (detail) node.append(element('span', detail, 'workflow-node-detail'));
      for (const [target, label] of edges(step)) {
        levels.set(target, Math.max(levels.get(target) || 0, level + 1));
        if (numbers.has(target)) {
          const style = label === 'Next' ? 'visually-hidden' : 'workflow-edge';
          node.append(element('span', label + ' → ' + numbers.get(target), style));
        }
      }
      nodes.set(step.id, row);
      row.append(node);
      columns[level].append(row);
    }
    const wires = element('div', undefined, 'workflow-wires');
    wires.setAttribute('aria-hidden', 'true');
    const longRoutes = definition.steps.flatMap(step => edges(step)
      .filter(([id]) => levels.get(id) > (levels.get(step.id) || 0) + 1)
      .map(([id]) => step.id + ':' + id));
    if (longRoutes.length) map.style.paddingTop = 28 + longRoutes.length * 9 + 'px';
    map.append(wires, ...columns.filter(Boolean));
    viewport.append(map);
    function draw() {
      if (!map.isConnected || !map.offsetWidth) return;
      const lines = [];
      for (const step of definition.steps) {
        const start = nodes.get(step.id);
        const routes = edges(step);
        for (const [index, [id]] of routes.entries()) {
          const end = nodes.get(id);
          if (!end) continue;
          const x1 = start.offsetLeft + start.offsetWidth;
          const y1 = start.offsetTop + start.offsetHeight * (index + 1) / (routes.length + 1);
          const x2 = end.offsetLeft;
          const y2 = end.offsetTop + end.offsetHeight / 2;
          const bend = x1 + Math.min(18 + index * 12, (x2 - x1) / 2);
          lines.push(wire(x1, y1, bend - x1, 1));
          const lane = longRoutes.indexOf(step.id + ':' + id);
          if (lane >= 0) {
            const top = 16 + lane * 9;
            const approach = x2 - 12;
            lines.push(wire(bend, top, 1, y1 - top), wire(bend, top, approach - bend, 1),
              wire(approach, top, 1, y2 - top), wire(approach, y2, x2 - approach, 1, true));
          } else {
            lines.push(wire(bend, Math.min(y1, y2), 1, Math.abs(y2 - y1)),
              wire(bend, y2, x2 - bend, 1, true));
          }
        }
      }
      wires.replaceChildren(...lines);
    }
    // The coordinates depend on rendered step labels, including their final font metrics.
    requestAnimationFrame(draw);
    document.fonts.ready.then(draw);
    return viewport;
  }

  function wire(left, top, width, height, arrow = false) {
    const line = element('span', undefined, arrow ? 'workflow-wire-end' : '');
    Object.assign(line.style, { left: left + 'px', top: top + 'px', width: width + 'px', height: height + 'px' });
    return line;
  }

  function selectStep(state, id) {
    state.selected = id;
    if (state.dirty) markDirty(state);
    const editor = state.root.querySelector('.workflow-editor');
    for (const node of editor.querySelectorAll('[data-step]')) {
      node.setAttribute('aria-pressed', String(node.dataset.step === id));
    }
    editor.querySelector('.workflow-inspector').replaceWith(inspector(state));
  }

  function field(label, control) {
    const wrapper = element('label', undefined, 'workflow-field');
    wrapper.append(element('span', label), control);
    return wrapper;
  }

  function markDirty(state) {
    state.dirty = true;
    unsaved.set(state.workflow.id, {
      draft: state.draft, revision: state.workflow.draft_revision, selected: state.selected,
    });
    state.root.querySelector('.workflow-edit-state').textContent = 'Unsaved changes';
  }

  function input(state, target, key, options) {
    const control = element(options ? 'select' : 'input');
    if (options) {
      const choices = [...options];
      if (target[key] && !choices.includes(target[key])) choices.unshift(target[key]);
      for (const value of choices) {
        const index = ['next', 'from', 'on_failure', 'on_clear'].includes(key)
          ? state.draft.steps.findIndex(step => step.id === value) : -1;
        const name = index >= 0 ? (index + 1) + '. ' + labels[state.draft.steps[index].action.type] : value;
        const option = element('option', key === 'trigger' ? triggers[value] : name || 'Select a repository');
        option.value = value;
        control.append(option);
      }
    }
    control.value = target[key] || '';
    control.addEventListener(options ? 'change' : 'input', () => {
      target[key] = control.value || (['repository', 'branch', 'next'].includes(key) ? null : '');
      markDirty(state);
    });
    if (['repository', 'heading', 'next', 'on_failure', 'on_clear'].includes(key)) {
      // The map can refresh without replacing the active editor field.
      control.addEventListener('change', () => {
        const previous = state.root.querySelector('.workflow-graph');
        const position = [previous.scrollLeft, previous.scrollTop];
        const next = graph(state);
        previous.replaceWith(next);
        next.scrollTo(...position);
      });
    }
    return control;
  }

  function inspector(state) {
    const panel = element('section', undefined, 'workspace-pane workflow-inspector');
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
    markDirty(state);
    render(state);
    state.root.querySelector('[data-step][aria-pressed="true"]')?.focus();
  }

  async function save(state) {
    if (!state.dirty) return;
    const draft = state.draft;
    state.workflow = await api('/workflows/' + state.workflow.id, {
      method: 'PUT', body: { revision: state.workflow.draft_revision, definition: draft },
    });
    state.draft = structuredClone(state.workflow.definition);
    state.dirty = false;
    if (unsaved.get(state.workflow.id)?.draft === draft) unsaved.delete(state.workflow.id);
  }

  async function begin(state, mode) {
    state.runSelection = (state.runSelection || 0) + 1;
    if (mode === 'test') await save(state);
    const revision = mode === 'test' ? state.workflow.draft_revision : state.workflow.published_revision;
    state.run = await api('/workflows/' + state.workflow.id + '/runs', { method: 'POST', body: { mode, revision } });
    state.followLatest = false;
    state.panel = 'runs';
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
          else state.root.querySelector('.workflow-tabs [aria-selected="true"]')?.focus();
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
    if (!trace) return;
    const focused = trace.contains(document.activeElement) ? document.activeElement.dataset.runFocus : undefined;
    const previousGraph = trace.querySelector('.workflow-graph');
    const graphPosition = previousGraph && [previousGraph.scrollLeft, previousGraph.scrollTop];
    trace.replaceChildren();
    if (!state.run) {
      trace.append(element('p', 'No runs yet. Test the draft to start the first run.', 'meta'));
      return;
    }
    const run = state.run;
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
    const toolbar = element('header', undefined, 'workspace-surface-heading workflow-run-toolbar');
    const graphLabel = button(state.runGraphOpen ? 'Hide run graph' : 'View run graph', () => {
      state.runGraphOpen = !state.runGraphOpen;
      renderRun(state);
    });
    graphLabel.dataset.runFocus = 'run-graph';
    graphLabel.setAttribute('aria-expanded', String(Boolean(state.runGraphOpen)));
    toolbar.append(field('Run', picker), graphLabel);
    trace.append(toolbar);
    if (state.runGraphOpen) {
      const map = graph(state, run.definition, true);
      map.dataset.runFocus = 'run-map';
      trace.append(map);
      if (graphPosition) map.scrollTo(...graphPosition);
    }
    const timeline = element('section', undefined, 'workspace-pane workflow-timeline');
    const heading = element('div', undefined, 'workflow-run-heading');
    const timelineTitle = element('div', undefined, 'marked-heading');
    timelineTitle.append(sectionMark('activity'), element('h3', 'Run timeline'));
    heading.append(timelineTitle, statusBadge(statusLabel(run.status), run.status === 'waiting' ? 'needs_confirmation' : run.status));
    timeline.append(heading);
    const list = element('ol', undefined, 'work-events');
    for (const step of run.steps) {
      const node = run.definition.steps.find(item => item.id === step.id);
      const row = element('li', undefined, 'timeline-event');
      const stepName = step.heading || labels[node.action.type];
      row.append(element('span', stepName));
      if (step.branch) {
        const route = edges(node).filter(([id]) => id === step.branch);
        const next = run.definition.steps.findIndex(item => item.id === step.branch) + 1;
        row.append(element('span', (route.length === 1 ? route[0][1] + ' · ' : '') + 'Continued to step ' + next, 'meta'));
      }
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
        }, 'secondary run-result-action');
        artifact.prepend(icon('records'));
        artifact.dataset.runFocus = 'result-' + step.id;
        artifact.setAttribute('aria-label', 'View result for ' + stepName);
        artifact.setAttribute('aria-controls', 'workflow-check-results');
        if (state.openResult?.id === step.id) artifact.setAttribute('aria-current', 'true');
        row.append(artifact);
      }
      list.append(row);
    }
    timeline.append(list);
    if (run.detail) timeline.append(element('p', run.detail, 'meta'));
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
      timeline.append(approval);
    }
    const columns = element('div', undefined, 'workspace-columns workflow-run-columns');
    columns.append(timeline);
    if (run.steps.some(step => step.result)) {
      const result = element('section', undefined, 'workspace-pane workflow-result');
      result.id = 'workflow-check-results';
      const identity = element('div', undefined, 'marked-heading');
      identity.append(sectionMark('records'), element('h3', 'Check results'));
      result.append(identity);
      if (state.openResult && run.steps.some(step => step.id === state.openResult.id && step.result)) {
        result.append(checkResult(state.openResult.data, state.openResult.heading));
      } else {
        result.append(element('p', 'Choose View result on a step.', 'meta'));
      }
      columns.append(result);
    }
    trace.append(columns);
    if (focused) {
      const replacement = [...trace.querySelectorAll('[data-run-focus]')]
        .find(node => node.dataset.runFocus === focused);
      if (replacement) replacement.focus({ preventScroll: true });
      else picker.focus();
    }
  }

  function versionBadges(state) {
    const badges = element('div', undefined, 'row-actions');
    badges.append(statusBadge('Draft v' + state.workflow.draft_revision, 'received'));
    if (state.workflow.published_revision) {
      badges.append(statusBadge('Published v' + state.workflow.published_revision, 'completed'));
    }
    return badges;
  }

  function draftActions(state) {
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
    return actions;
  }

  function draftEditor(state) {
    const editor = element('section', undefined, 'workspace-surface workspace-columns workflow-editor');
    const canvas = element('div', undefined, 'workflow-canvas');
    const heading = element('header', undefined, 'workspace-surface-heading');
    const edited = element('p', state.dirty ? 'Unsaved changes' : '', 'meta workflow-edit-state');
    edited.setAttribute('role', 'status');
    heading.append(element('h2', 'Workflow graph'), edited);
    canvas.append(heading, graph(state));
    const controls = element('div', undefined, 'workflow-controls');
    const settings = element('section', undefined, 'workspace-pane workflow-properties');
    settings.append(
      element('h3', 'Workflow settings'),
      field('Workflow name', input(state, state.draft, 'title')),
      field('Trigger', input(state, state.draft, 'trigger', Object.keys(triggers))),
    );
    controls.append(inspector(state), settings);
    editor.append(canvas, controls);
    return editor;
  }

  function runHistory(state) {
    const panel = element('section', undefined, 'workflow-history');
    if (state.workflow.published_trigger === 'manual') {
      const actions = element('div', undefined, 'row-actions workflow-history-actions');
      actions.append(writeButton(state, 'Run published', () => begin(state, 'published'), 'primary'));
      panel.append(actions);
    }
    panel.append(element('div', undefined, 'workspace-surface workflow-run'));
    return panel;
  }

  function workflowNavigation(state) {
    const tabs = element('div', undefined, 'workflow-tabs');
    tabs.setAttribute('role', 'tablist');
    tabs.setAttribute('aria-label', 'Workflow views');
    function choose(id) {
      if (state.panel !== id) {
        state.panel = id;
        render(state);
      }
      state.root.querySelector('.workflow-tabs [aria-selected="true"]').focus({ preventScroll: true });
    }
    const views = [['builder', 'Builder'], ['runs', 'Run history']];
    for (const [id, title] of views) {
      const tab = button(title, () => choose(id), 'quiet');
      tab.id = 'workflow-tab-' + id;
      tab.setAttribute('role', 'tab');
      tab.setAttribute('aria-selected', String(state.panel === id));
      tab.setAttribute('aria-controls', 'workflow-panel-' + id);
      tab.tabIndex = state.panel === id ? 0 : -1;
      tabs.append(tab);
    }
    tabs.addEventListener('keydown', event => {
      const [first, last] = views.map(([id]) => id);
      const other = state.panel === first ? last : first;
      const targets = { ArrowLeft: other, ArrowRight: other, Home: first, End: last };
      if (!Object.hasOwn(targets, event.key)) return;
      event.preventDefault();
      choose(targets[event.key]);
    });
    const nav = element('div', undefined, 'workflow-nav');
    const controls = element('div', undefined, 'row-actions workflow-nav-controls');
    controls.append(versionBadges(state));
    if (state.panel === 'builder') controls.append(draftActions(state));
    nav.append(tabs, controls);
    return nav;
  }

  function render(state) {
    setTitle(state.workflow.definition.title);
    state.root.replaceChildren(workflowNavigation(state));
    if (state.workflow.published_trigger === 'webhook') {
      const endpoint = element('div', undefined, 'workflow-endpoint');
      endpoint.append(element('span', 'Published webhook', 'meta'), element('code', location.origin + workspacePath + '/hooks/workflow/' + state.workflow.id));
      state.root.append(endpoint);
    }
    const panel = state.panel === 'builder' ? draftEditor(state) : runHistory(state);
    panel.id = 'workflow-panel-' + state.panel;
    panel.setAttribute('role', 'tabpanel');
    panel.setAttribute('aria-labelledby', 'workflow-tab-' + state.panel);
    state.root.append(panel);
    // Keep both tab targets present while rendering only the active view.
    const inactive = element('div');
    inactive.id = 'workflow-panel-' + (state.panel === 'builder' ? 'runs' : 'builder');
    inactive.hidden = true;
    state.root.append(inactive);
    if (state.panel === 'runs') renderRun(state);
  }

  return { list, open };
}
