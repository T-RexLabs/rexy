'use strict';

const prompt = document.querySelector('#prompt');
const status = document.querySelector('#status');
const context = document.querySelector('#context');
const jobPreview = document.querySelector('#job-preview');
const inputGroup = document.querySelector('#input-group');
const workHistory = document.querySelector('#work-history');
const workPanel = document.querySelector('#work-panel');
const welcome = document.querySelector('#welcome');
const home = document.querySelector('#close-work');
const examples = document.querySelector('#examples');
const drawer = document.querySelector('#drawer');
const content = document.querySelector('#drawer-content');
const drawerStatus = document.querySelector('#drawer-status');
const count = document.querySelector('#activity-count');
const send = document.querySelector('#send');

const names = {
  'calendar.availability': 'Book a meeting',
  'documents.find': 'Presentations',
  'telemetry.investigate': 'Investigation',
};

let intent = newIntent();
let revision = 0;
let timer;
let request;
let selection;
let attendee;
let calendar = newCalendar();
let card;
let lastType;
let presentedText;
let activeView;
let jobs = [];
let currentJob;
let dismissed;
let work;
const workDrafts = new Map();

function newIntent() {
  return crypto.randomUUID();
}

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function button(text, callback, className = 'secondary') {
  const node = element('button', text, className);
  node.type = 'button';
  node.addEventListener('click', callback);
  return node;
}

async function api(path, { method = 'GET', body, signal } = {}) {
  const options = { method, signal };
  if (body !== undefined) {
    options.headers = { 'Content-Type': 'application/json' };
    options.body = JSON.stringify(body);
  }
  const response = await fetch(path, options);
  if (response.status === 204) return null;
  const value = await response.json();
  if (!response.ok) throw new Error(value.error || 'The request could not be completed.');
  return value;
}

function report(message = '') {
  const surface = drawer.open ? drawerStatus : status;
  surface.textContent = message;
}

function updatePrompt() {
  report();
  if (work) {
    sizePrompt();
    return;
  }
  selection = undefined;
  calendar = newCalendar();
  dismissed = undefined;
  if (currentJob && !card?.card) {
    currentJob = undefined;
    renderCard();
  }
  sizePrompt();
  preview();
}

function sizePrompt() {
  const value = prompt.value.trim();
  send.disabled = !value || Boolean(work && (work.job.status !== 'completed' || value === work.original || work.sending));
  prompt.style.height = 'auto';
  prompt.style.height = prompt.scrollHeight + 'px';
}

function preview(refine = false) {
  clearTimeout(timer);
  request?.abort();
  const next = ++revision;
  const text = prompt.value;
  timer = setTimeout(async () => {
    const call = new AbortController();
    request = call;
    try {
      const result = await api('/draft', {
        method: 'POST', signal: call.signal,
        body: { id: intent, revision: next, text, attendee, capability: selection, refine, calendar: calendarContext() },
      });
      if (next !== revision || next === dismissed || result.revision !== next) return;
      const changed = card?.capability !== result.capability;
      const first = card === undefined;
      card = result;
      presentedText = text;
      if (result.run) {
        currentJob = result.run.key;
        remember(result.run);
        openWork(result.run, { preserve: true });
        return;
      }
      if (result.card?.type === 'meeting') updateCalendar(result.card);
      renderCard();
      if ((changed || first) && result.card) observe('open');
      if (result.refine && !attendee && !calendar.week) preview(true);
    } catch (error) {
      if (error.name !== 'AbortError' && next === revision) report(error.message);
    }
  }, refine ? 300 : 150);
}

function observe(kind, capability = card?.capability) {
  if (!capability || !card) return;
  const values = { draft: intent, revision: card.revision, kind, capability };
  api('/feedback', { method: 'POST', body: values }).catch(() => {});
}

function renderCard() {
  if (work) return;
  const focus = document.activeElement;
  const previousFocus = context.contains(focus) || jobPreview.contains(focus) ? focus.dataset.focus : undefined;
  context.replaceChildren();
  jobPreview.replaceChildren();
  context.hidden = !card?.card;
  jobPreview.hidden = !currentJob;
  examples.hidden = Boolean(card?.card || currentJob);
  if (card?.card) {
    const type = card.card.type;
    const panel = element('article', undefined, type === lastType ? 'context-card' : 'context-card enter');
    lastType = type;
    if (type === 'meeting') panel.setAttribute('aria-label', 'Booking options');
    else panel.append(element('h2', names[card.capability]));
    if (type === 'meeting') renderMeeting(panel, card.card);
    if (type === 'presentations') renderPresentations(panel, card.card);
    if (type === 'investigation') renderInvestigation(panel, card.card);
    const alternatives = card.candidates.filter(id => id !== card.capability);
    if (alternatives.length) {
      const choices = element('div', undefined, 'filters');
      for (const id of alternatives) {
        choices.append(button(names[id], () => {
          observe('correct', id);
          selection = id;
          preview();
        }));
      }
      panel.append(choices);
    }
    context.append(panel);
  } else {
    lastType = undefined;
  }
  if (currentJob) {
    const job = jobs.find(item => item.key === currentJob);
    if (job) jobPreview.append(activityItem(job));
    else jobPreview.append(element('p', 'Rexy is starting…', 'status'));
  }
  if (previousFocus) {
    [...context.querySelectorAll('[data-focus]'), ...jobPreview.querySelectorAll('[data-focus]')]
      .find(node => node.dataset.focus === previousFocus)?.focus({ preventScroll: true });
  }
}

function choices(label) {
  const fieldset = element('fieldset');
  const options = element('div', undefined, 'filters');
  fieldset.append(element('legend', label), options);
  return [fieldset, options];
}

function option(name, id, selected, tag, callback) {
  const item = button(name, callback, tag);
  item.dataset.focus = id;
  item.setAttribute('aria-pressed', String(selected));
  return item;
}

function newCalendar() {
  return { days: new Map(), week: undefined, allDay: false, allTimes: false, initialized: false, edited: false, suggested: undefined };
}

function calendarContext() {
  const now = new Date();
  const today = [now.getFullYear(), now.getMonth() + 1, now.getDate()].map(value => String(value).padStart(2, '0')).join('-');
  return { today, time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC', week: calendar.week };
}

function dateLabel(date, options) {
  return new Intl.DateTimeFormat(undefined, { ...options, timeZone: 'UTC' }).format(new Date(date + 'T00:00:00Z'));
}

function shiftWeek(date, weeks) {
  const day = new Date(date + 'T00:00:00Z');
  day.setUTCDate(day.getUTCDate() + weeks * 7);
  return day.toISOString().slice(0, 10);
}

function preferredTimes(day, hint) {
  return calendar.allTimes || !hint ? day.times : day.suggested_times;
}

function updateCalendar(meeting) {
  if (attendee && attendee !== meeting.attendee?.id) attendee = undefined;
  const requested = meeting.week.requested_days;
  const signature = JSON.stringify([meeting.week.start, requested, meeting.time_hint]);
  if (!calendar.initialized || !calendar.edited && signature !== calendar.suggested) {
    calendar.allDay = meeting.time_hint?.period === 'all_day';
    const firstAvailable = meeting.week.days.find(day => calendar.allDay ? day.all_day : preferredTimes(day, meeting.time_hint).length);
    const initial = requested.length ? requested : firstAvailable ? [firstAvailable.date] : [];
    calendar.days = new Map(initial.map(date => [date, undefined]));
    calendar.initialized = true;
    calendar.suggested = signature;
  }
  const proposed = new Map(meeting.proposed_slots.map(slot => [slot.date, slot.id]));
  for (const [date, selected] of calendar.days) {
    const day = meeting.week.days.find(day => day.date === date);
    if (calendar.allDay) {
      if (day) calendar.days.set(date, day.all_day);
      else if (proposed.has(date)) calendar.days.set(date, proposed.get(date));
    } else if (day && !day.times.some(slot => slot.id === selected)) {
      const preferred = preferredTimes(day, meeting.time_hint);
      const timed = preferred.length === 1 && preferred[0].end ? preferred[0].id : undefined;
      calendar.days.set(date, proposed.get(date) || timed);
    } else if (!day && !selected && proposed.has(date)) {
      calendar.days.set(date, proposed.get(date));
    }
  }

}

function renderAttendees(panel, meeting) {
  if (meeting.people.length) {
    const [people, options] = choices('Attendee');
    for (const person of meeting.people) {
      options.append(option(person.name + ' · ' + person.team, person.id, meeting.attendee?.id === person.id, 'person', () => {
        attendee = person.id;
        calendar.days = new Map(Array.from(calendar.days.keys(), day => [day, undefined]));
        preview();
      }));
    }
    panel.append(people);
  } else if (!meeting.personal_only) {
    const hint = meeting.name ? 'No attendee matches “' + meeting.name + '”.' : 'Enter an attendee name.';
    panel.append(element('p', hint, 'meta'));
  }
}

function renderWeek(panel, meeting) {
  const { week } = meeting;
  const controls = element('div', undefined, 'calendar-controls');
  const lastDate = week.days.at(-1).date;
  const spansYears = week.start.slice(0, 4) !== lastDate.slice(0, 4);
  const first = dateLabel(week.start, spansYears
    ? { day: 'numeric', month: 'short', year: 'numeric' }
    : { day: 'numeric', month: 'short' });
  const last = dateLabel(lastDate, { day: 'numeric', month: 'short', year: 'numeric' });
  controls.append(element('h3', first + ' – ' + last));
  const navigation = element('div', undefined, 'calendar-nav');
  for (const [direction, label, glyph, limit] of [
    [-1, 'Previous week', '‹', week.earliest_week], [1, 'Next week', '›', week.latest_week],
  ]) {
    const move = button(glyph, () => {
      if (prompt.value !== presentedText) return;
      calendar.edited = true;
      calendar.week = shiftWeek(calendar.week || week.start, direction);
      preview();
    }, 'quiet calendar-arrow');
    move.setAttribute('aria-label', label);
    move.dataset.focus = label;
    move.disabled = week.start === limit;
    navigation.append(move);
  }
  controls.append(navigation);
  panel.append(controls);
  const days = element('div', undefined, 'calendar-week');
  days.setAttribute('role', 'group');
  days.setAttribute('aria-label', 'Dates');
  for (const day of week.days) {
    const selected = calendar.days.has(day.date);
    const available = calendar.allDay ? day.all_day : day.times.length;
    const control = option('', 'date-' + day.date, selected, 'calendar-day', () => {
      if (prompt.value !== presentedText) return;
      calendar.edited = true;
      if (selected) calendar.days.delete(day.date);
      else calendar.days.set(day.date, calendar.allDay ? day.all_day : undefined);
      renderCard();
    });
    control.append(
      element('span', dateLabel(day.date, { weekday: 'short' })),
      element('strong', dateLabel(day.date, { day: 'numeric' })),
    );
    control.setAttribute('aria-label', dateLabel(day.date, { dateStyle: 'full' }));
    control.disabled = day.date < week.today || !available && !selected || !selected && calendar.days.size >= 14;
    if (day.date === week.today) control.setAttribute('aria-current', 'date');
    days.append(control);
  }
  panel.append(days);
}

function slotLabel(slot) {
  return slot.end ? slot.time + '–' + slot.end : slot.time;
}

function savedSlotLabel(id) {
  return id.slice(11).split('-').map(time => time.replace(/^(..)(..)$/, '$1:$2')).join('–');
}

function renderTimes(panel, meeting) {
  const tools = element('div', undefined, 'calendar-tools');
  tools.append(option('All day', 'all-day', calendar.allDay, 'slot', () => {
    calendar.edited = true;
    calendar.allDay = !calendar.allDay;
    const visible = new Map(meeting.week.days.map(day => [day.date, day.all_day]));
    calendar.days = new Map(Array.from(calendar.days.keys()).filter(date => !calendar.allDay || visible.get(date))
      .map(date => [date, calendar.allDay ? visible.get(date) : undefined]));
    renderCard();
  }));
  if (meeting.time_hint && !calendar.allDay && meeting.time_hint.period !== 'all_day') {
    tools.append(option('Show all times', 'all-times', calendar.allTimes, 'slot', () => {
      calendar.allTimes = !calendar.allTimes;
      renderCard();
    }));
  }
  if (meeting.time_hint?.source === 'previous') {
    tools.append(element('span', 'From the last occurrence', 'meta'));
  }
  panel.append(tools);
  const selected = Array.from(calendar.days.entries()).sort(([a], [b]) => a.localeCompare(b));
  for (const [date, value] of selected) {
    const label = dateLabel(date, { weekday: 'short', month: 'short', day: 'numeric' });
    const day = meeting.week.days.find(day => day.date === date);
    const [group, options] = choices(label);
    if (calendar.allDay || !day) {
      const label = value ? (calendar.allDay ? 'All day' : savedSlotLabel(value)) : 'Choose a time';
      options.append(element('span', calendar.allDay && !value ? 'Unavailable' : label, 'meta'));
    } else {
      for (const time of preferredTimes(day, meeting.time_hint)) {
        options.append(option(slotLabel(time), time.id, value === time.id, 'slot', () => {
          calendar.edited = true;
          calendar.days.set(date, time.id);
          renderCard();
        }));
      }
      if (!options.childNodes.length) options.append(element('span', 'Requested time unavailable.', 'meta'));
      if (value && !preferredTimes(day, meeting.time_hint).some(time => time.id === value)) {
        options.append(element('span', 'Selected ' + savedSlotLabel(value), 'meta'));
      }
    }
    const remove = button('Remove', () => {
      calendar.edited = true;
      calendar.days.delete(date);
      renderCard();
    }, 'quiet calendar-remove');
    remove.setAttribute('aria-label', 'Remove ' + label);
    remove.dataset.focus = 'remove-' + date;
    options.append(remove);
    group.className = 'calendar-selection';
    panel.append(group);
  }
}

function renderMeeting(panel, meeting) {
  renderAttendees(panel, meeting);
  renderWeek(panel, meeting);
  renderTimes(panel, meeting);
  const slots = Array.from(calendar.days.values()).filter(Boolean);
  const footer = element('div', undefined, 'calendar-controls calendar-footer');
  footer.append(element('span', meeting.week.time_zone, 'meta'));
  const label = meeting.personal_only ? 'Book on my calendar' : slots.length > 1 ? 'Book ' + slots.length + ' days' : 'Book meeting';
  const booking = button(label, async () => {
    if (prompt.value !== presentedText || attendee && attendee !== meeting.attendee?.id) return;
    if (await perform('/book', {
      id: intent, person: meeting.attendee?.id, slots, time_zone: calendarContext().time_zone, kind: meeting.kind,
    })) resetComposer();
  }, 'primary');
  booking.dataset.focus = 'book';
  booking.disabled = slots.length === 0 || slots.length !== calendar.days.size || slots.length > 14
    || !meeting.personal_only && !meeting.attendee || Boolean(attendee && attendee !== meeting.attendee?.id);
  footer.append(booking);
  panel.append(footer);
}

function renderPresentations(panel, result) {
  if (result.sender) panel.append(element('p', 'Shared by ' + result.sender.name, 'meta'));
  if (!result.documents.length) panel.append(element('p', 'No matching presentations.', 'meta'));
  const list = element('ul', undefined, 'list');
  for (const document of result.documents) {
    const item = element('li');
    item.append(element('h3', document.title));
    const activity = document.last_opened ? 'Opened ' + document.last_opened : 'Updated ' + document.last_modified;
    item.append(element('p', document.source + ' · ' + activity, 'meta'));
    list.append(item);
  }
  panel.append(list);
}

function renderInvestigation(panel, result) {
  if (!result.scope) {
    panel.append(element('p', 'Specify the environment to see sources.', 'meta'));
    return;
  }
  const { team, services, environment } = result.scope;
  panel.append(element('p', [team, environment, services.join(', ')].join(' · '), 'meta'));
  renderSources(panel, result.sources);
  const previousScope = jobs.find(job => job.key === currentJob)?.plan?.investigation;
  if (!card.run && JSON.stringify(previousScope) !== JSON.stringify(result.scope)) {
    const start = button('Start read-only investigation', () => {
      if (prompt.value === presentedText) {
        perform('/investigate', { id: intent, scope: result.scope, request: prompt.value }, { open: true });
      }
    }, 'primary');
    start.dataset.focus = 'start';
    panel.append(start);
  }
}

function renderSources(panel, sources) {
  if (!sources?.length) return;
  const list = element('ul', undefined, 'list');
  for (const source of sources) {
    const item = element('li');
    item.append(element('h3', source.service));
    item.append(element('p', source.summary, 'meta'));
    for (const reference of source.references) item.append(element('small', reference, 'reference'));
    list.append(item);
  }
  panel.append(list);
}

async function perform(path, body, options = {}) {
  try {
    const job = await api(path, { method: 'POST', body });
    currentJob = job.key;
    remember(job);
    if (options.open) openWork(job, { preserve: true, submitted: true });
    report();
    return true;
  } catch (error) {
    report(error.message);
    return false;
  }
}

function remember(job) {
  jobs = [job, ...jobs.filter(item => item.key !== job.key)];
  renderCard();
  updateActivity();
}

function resetComposer() {
  clearTimeout(timer);
  request?.abort();
  revision++;
  prompt.value = '';
  prompt.style.height = '';
  send.disabled = true;
  selection = undefined;
  attendee = undefined;
  calendar = newCalendar();
  card = undefined;
  intent = newIntent();
  renderCard();
  prompt.focus();
}

function scoped(job) {
  return Boolean(job.plan?.investigation && job.status !== 'linked');
}

function animateComposer(before) {
  if (matchMedia('(prefers-reduced-motion: reduce)').matches || typeof inputGroup.animate !== 'function') return;
  const after = inputGroup.getBoundingClientRect();
  if (!before.width || !after.width) return;
  inputGroup.getAnimations().forEach(animation => animation.cancel());
  inputGroup.animate([
    { transform: `translate(${before.x - after.x}px, ${before.y - after.y}px) scaleX(${before.width / after.width})` },
    { transform: 'none' },
  ], { duration: 340, easing: 'cubic-bezier(.2, .75, .25, 1)' });
}

function openWork(job, { preserve = false, submitted = false } = {}) {
  if (!scoped(job) || work?.key === job.key) return;
  const prior = inputGroup.getBoundingClientRect();
  const homeDraft = work?.homeDraft ?? prompt.value;
  if (work) saveWorkDraft();
  clearTimeout(timer);
  request?.abort();
  revision++;
  if (drawer.open) drawer.close();

  const saved = workDrafts.get(job.key);
  work = {
    key: job.key, job, homeDraft, original: preserve ? prompt.value.trim() : saved?.original,
    messageId: saved?.messageId || newIntent(),
  };
  if (!preserve) prompt.value = saved?.text || '';
  prompt.placeholder = 'Follow up…';
  document.body.classList.add('work-mode');
  for (const node of [welcome, context, examples, jobPreview]) node.hidden = true;
  for (const node of [home, workHistory, workPanel]) node.hidden = false;
  renderWork();
  sizePrompt();
  animateComposer(prior);
  if (submitted && document.activeElement !== prompt) {
    prompt.focus({ preventScroll: true });
    prompt.select();
  } else if (!preserve) {
    home.focus({ preventScroll: true });
  }
  loadWork(work);
}

function saveWorkDraft() {
  work.controller?.abort();
  clearTimeout(work.timer);
  workDrafts.set(work.key, { text: prompt.value, original: work.original, messageId: work.messageId });
}

function closeWork() {
  if (!work) return;
  const prior = inputGroup.getBoundingClientRect();
  const { homeDraft } = work;
  saveWorkDraft();
  work = undefined;
  prompt.value = homeDraft;
  prompt.placeholder = 'Ask or find something';
  report();
  document.body.classList.remove('work-mode');
  welcome.hidden = false;
  for (const node of [home, workHistory, workPanel]) node.hidden = true;
  renderCard();
  sizePrompt();
  animateComposer(prior);
  prompt.focus({ preventScroll: true });
}

const busyStates = ['received', 'queued', 'confirmed', 'starting', 'running', 'stopping'];

async function loadWork(current) {
  clearTimeout(current.timer);
  current.controller?.abort();
  const call = new AbortController();
  current.controller = call;
  try {
    const view = await api('/work/' + current.key, { signal: call.signal });
    if (work !== current || call.signal.aborted) return;
    const serialized = JSON.stringify(view);
    if (serialized !== current.snapshot) {
      current.snapshot = serialized;
      current.view = view;
      current.job = view.job;
      renderWork();
      sizePrompt();
    }
  } catch (error) {
    if (work === current && error.name !== 'AbortError') report(error.message);
  } finally {
    if (work === current && !call.signal.aborted && (busyStates.includes(current.job.status) || !current.view)) {
      current.timer = setTimeout(() => loadWork(current), 350);
    }
  }
}

function renderWork() {
  const { job, view } = work;
  const scope = job.plan.investigation;
  const previousFocus = workPanel.contains(document.activeElement) ? document.activeElement.dataset.focus : undefined;
  const traceOpen = workPanel.querySelector('details')?.open;
  const trigger = view?.trigger?.type === 'latency_alert' ? 'Latency alert · ' + view.trigger.service : '';
  workHistory.replaceChildren(
    element('h2', view?.request || job.plan.request || trigger || 'Read-only investigation'),
    element('p', [scope.team, scope.environment, scope.services.join(', ')].join(' · '), 'meta'),
  );
  if (view?.messages.length) {
    const thread = element('ul', undefined, 'work-messages');
    thread.setAttribute('aria-label', 'Follow-ups');
    for (const message of view.messages) thread.append(element('li', message.text, 'prose'));
    workHistory.append(thread);
  }

  const header = element('header', undefined, 'work-heading');
  const title = element('h2', scope.environment === 'production' ? 'Production investigation' : 'Investigation');
  title.id = 'work-title';
  const actions = element('div', undefined, 'row-actions');
  const state = element('span', statusLabel(job.status), 'work-state');
  state.setAttribute('role', 'status');
  actions.append(state);
  if (busyStates.includes(job.status) && job.status !== 'stopping' && job.status !== 'received') {
    const stop = button('Stop', () => changeWork('stop'));
    stop.dataset.focus = 'stop-work';
    actions.append(stop);
  }
  header.append(title, actions);
  workPanel.replaceChildren(header);
  if (job.status === 'needs_confirmation') {
    const review = element('section', undefined, 'work-card');
    review.append(element('h3', 'Review investigation'), element('p', job.detail, 'prose'));
    if (job.plan.effects.some(effect => effect.type === 'notify')) {
      review.append(element('p', 'Send a notification to the mock channel.', 'meta'));
    }
    const start = button('Confirm', () => changeWork('confirm'), 'primary');
    start.dataset.focus = 'confirm-work';
    review.append(start);
    workPanel.append(review);
  } else {
    renderWorkResult(workPanel, job, view);
  }
  if (trigger || view?.steps.length) renderWorkTrace(workPanel, view, trigger, traceOpen);
  if (previousFocus) {
    [...workPanel.querySelectorAll('[data-focus]')].find(node => node.dataset.focus === previousFocus)?.focus({ preventScroll: true });
  }
}

const stepLabels = {
  run_started: 'Started investigation',
  reading_sources: 'Reading connected telemetry',
  sources_checked: 'Checked connected telemetry',
  source_read_failed: 'Could not read current sources',
  run_paused: 'Investigation paused',
};

function renderWorkResult(panel, job, view) {
  const steps = view?.steps || [];
  const latest = steps.at(-1);
  const live = busyStates.includes(job.status);
  const start = steps.findLastIndex(step => step.kind === 'run_started');
  const read = steps.slice(Math.max(0, start)).findLast(step => step.kind === 'sources_checked');
  const sources = live ? job.status === 'running' ? read?.sources : [] : job.sources;
  const section = element('section', undefined, 'work-card');
  if (live) {
    const phase = job.status === 'stopping' ? 'Stopping investigation'
      : job.status === 'running' && latest ? stepLabels[latest.kind] : statusLabel(job.status);
    section.append(element('h3', phase));
  } else {
    section.append(element('h3', job.status === 'completed' ? 'Findings' : statusLabel(job.status)));
    if (job.detail) section.append(element('p', job.detail, 'prose'));
  }
  renderSources(section, sources);
  panel.append(section);
}

function renderWorkTrace(panel, view, trigger, open) {
  const trace = element('details', undefined, 'work-trace');
  trace.open = Boolean(open);
  const summary = element('summary', 'Sources and events');
  summary.dataset.focus = 'source-events';
  trace.append(summary);
  const events = element('ol', undefined, 'work-events');
  if (trigger) events.append(element('li', trigger));
  for (const step of view?.steps || []) {
    const time = new Date(step.at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
    const row = element('li', stepLabels[step.kind]);
    row.append(element('time', time, 'meta'));
    events.append(row);
  }
  trace.append(events);
  panel.append(trace);
}

async function changeWork(action) {
  const active = work;
  try {
    const job = await api('/activity/' + active.key + '/' + action, { method: 'POST' });
    remember(job);
    if (work === active) {
      active.job = job;
      renderWork();
      sizePrompt();
      loadWork(active);
    }
  } catch (error) {
    if (work === active) report(error.message);
  }
}

async function sendFollowUp(text) {
  const active = work;
  if (send.disabled) return;
  active.sending = true;
  sizePrompt();
  try {
    const job = await api('/work/' + active.key + '/messages', { method: 'POST', body: { id: active.messageId, text } });
    remember(job);
    if (work !== active) return;
    active.job = job;
    active.messageId = newIntent();
    if (prompt.value.trim() === text) prompt.value = '';
    report();
    renderWork();
    loadWork(active);
  } catch (error) {
    if (work === active) report(error.message);
  } finally {
    if (work === active) {
      active.sending = false;
      sizePrompt();
    }
  }
}

home.addEventListener('click', closeWork);

function statusLabel(state) {
  return ({
    received: 'Received', queued: 'Queued', confirmed: 'Queued', starting: 'Starting', running: 'Running',
    completed: 'Complete', ignored: 'No action', linked: 'Linked',
    needs_confirmation: 'Confirmation needed', needs_review: 'Needs review',
    stopping: 'Stopping', stopped: 'Stopped', failed: 'Failed',
  })[state] || state;
}

function activityItem(job) {
  const item = element('article', undefined, 'card');
  item.append(element('h3', job.title));
  item.append(element('p', statusLabel(job.status), 'meta'));
  if (job.detail) item.append(element('p', job.detail, 'prose'));
  renderSources(item, job.sources.length ? job.sources : job.plan?.sources);
  for (const proof of job.proofs) {
    item.append(element('p', proof.description, 'meta'), element('small', proof.reference, 'reference'));
  }
  if (scoped(job)) {
    const open = button('View investigation', () => openWork(job));
    open.dataset.focus = job.key + '-open';
    item.append(open);
    return item;
  }
  let action;
  if (job.status === 'needs_confirmation') {
    if (job.plan?.effects.some(effect => effect.type === 'notify')) {
      item.append(element('p', 'Send a notification to the mock channel.', 'meta'));
    }
    action = ['confirm', 'Confirm'];
  }
  if (job.status === 'needs_review' && job.detail.includes('could not confirm the outcome')) action = ['retry', 'Check outcome again'];
  if (action) {
    const [route, label] = action;
    const control = button(label, () => perform('/activity/' + job.key + '/' + route), route === 'confirm' ? 'primary' : 'secondary');
    control.dataset.focus = job.key + '-' + route;
    item.append(control);
  }
  return item;
}

function updateActivity() {
  const unread = jobs.filter(job => job.status === 'needs_confirmation' || job.status === 'needs_review' || job.capability === 'calendar.resolve_conflict' && job.status === 'completed' || job.capability === 'telemetry.triage' && ['running', 'completed'].includes(job.status)).length;
  count.hidden = unread === 0;
  count.textContent = unread;
  if (activeView !== 'Activity') return;
  const focus = content.contains(document.activeElement) ? document.activeElement.dataset.focus : undefined;
  content.replaceChildren();
  if (!jobs.length) content.append(element('p', 'Activity will appear here.', 'meta'));
  for (const job of jobs) content.append(activityItem(job));
  if (focus) Array.from(content.querySelectorAll('[data-focus]')).find(node => node.dataset.focus === focus)?.focus();
}

function showDrawer(title) {
  activeView = title;
  document.querySelector('#drawer-title').textContent = title;
  drawerStatus.textContent = '';
  content.replaceChildren();
  if (!drawer.open) drawer.showModal();
}

function checkbox(title, checked, change) {
  const label = element('label', title);
  const input = element('input');
  input.type = 'checkbox';
  input.checked = checked;
  input.addEventListener('change', () => change(input.checked));
  label.append(input);
  return label;
}

async function showSettings() {
  showDrawer('Settings');
  try {
    const values = await api('/settings');
    if (activeView !== 'Settings') return;
    const settings = element('article');
    settings.append(element('h3', 'Automation'));
    const save = () => api('/settings', { method: 'PUT', body: values.policy }).catch(error => report(error.message));
    settings.append(checkbox('Reply to matching calendar conflicts', values.policy.auto_rsvp, value => { values.policy.auto_rsvp = value; save(); }));
    settings.append(checkbox('Start read-only investigations automatically', values.policy.auto_investigate, value => { values.policy.auto_investigate = value; save(); }));
    const label = element('label', 'Notifications');
    const channel = element('select');
    for (const [id, name] of [['start_page', 'Start page'], ['mock_channel', 'Mock channel and start page']]) {
      const option = element('option', name);
      option.value = id;
      channel.append(option);
    }
    channel.value = values.policy.notification;
    channel.addEventListener('change', () => { values.policy.notification = channel.value; save(); });
    label.append(channel);
    settings.append(label);
    content.append(settings);
    renderPreferences(values.preferences);
    const models = element('article');
    models.append(element('h3', 'Models'));
    models.append(element('p', 'Responses: ' + (values.responses ? 'Connected' : 'Local fixture'), 'meta'));
    models.append(element('p', 'Decisions: ' + (values.decisions ? (values.remote_drafts ? 'Drafts and events' : 'Events') : 'Local fixture'), 'meta'));
    content.append(models);
  } catch (error) {
    content.append(element('p', error.message, 'meta'));
  }
}

function renderPreferences(preferences) {
  if (!preferences.length) return;
  const panel = element('article');
  panel.append(element('h3', 'Personal card preferences'));
  for (const preference of preferences) {
    const group = element('div', undefined, 'row-actions');
    const input = element('input');
    input.type = 'text';
    input.maxLength = 160;
    input.value = preference.label;
    input.setAttribute('aria-label', names[preference.capability] + ' preference name');
    const save = async (action) => {
      const body = action === 'accept' ? { action, label: input.value } : { action };
      await api('/preferences/' + preference.capability, { method: 'PUT', body });
      showSettings();
    };
    group.append(input);
    const suggested = preference.status === 'suggested';
    group.append(
      button(suggested ? 'Use preference' : 'Save name', () => save('accept').catch(error => report(error.message)), 'primary'),
      button(suggested ? 'Dismiss' : 'Remove', () => save(suggested ? 'dismiss' : 'remove').catch(error => report(error.message))),
    );
    panel.append(group);
  }
  content.append(panel);
}

prompt.addEventListener('input', updatePrompt);
prompt.addEventListener('keydown', event => {
  if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
    event.preventDefault();
    if (!send.disabled) document.querySelector('#composer').requestSubmit();
  }
  if (event.key === 'Escape' && !work && card?.card) {
    observe('dismiss');
    dismissed = revision;
    card = undefined;
    renderCard();
  }
});
document.querySelector('#composer').addEventListener('submit', async event => {
  event.preventDefault();
  const text = prompt.value.trim();
  if (!text) return;
  if (work) {
    await sendFollowUp(text);
    return;
  }
  observe('submit');
  if (card?.card && prompt.value === presentedText) {
    context.querySelector('button')?.focus();
    return;
  }
  if (await perform('/chat', { id: intent, text })) resetComposer();
});
examples.addEventListener('click', event => {
  const text = event.target.dataset.seed;
  if (!text) return;
  prompt.value = text;
  prompt.focus();
  updatePrompt();
});
document.querySelector('#close-drawer').addEventListener('click', () => drawer.close());
drawer.addEventListener('close', () => { activeView = undefined; });
document.querySelector('#activity-button').addEventListener('click', () => { showDrawer('Activity'); updateActivity(); });
document.querySelector('#settings-button').addEventListener('click', showSettings);
document.querySelector('#scenarios-button').addEventListener('click', () => {
  showDrawer('Scenarios');
  for (const [id, name] of [
    ['conflict', 'Overlapping calendar invitations'],
    ['recovered', 'Recovered staging latency'],
    ['sustained', 'Sustained staging latency'],
    ['uncertain', 'Unclear staging alert'],
  ]) {
    content.append(button(name, async () => {
      showDrawer('Activity');
      updateActivity();
      await perform('/demo/' + id, {});
    }));
  }
});

const updates = new EventSource('/updates');
updates.addEventListener('message', event => {
  jobs = JSON.parse(event.data);
  const selected = work && jobs.find(job => job.key === work.key);
  if (selected && (selected.status !== work.job.status || selected.updated !== work.job.updated)) loadWork(work);
  renderCard();
  updateActivity();
});
