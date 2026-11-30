import { createSourceExplorer, sourceRecords } from './source-explorer.js';
import { workflowBuilder } from './workflow-builder.js';
import { button, element, modal, statusBadge } from './ui.js';

const prompt = document.querySelector('#prompt');
const status = document.querySelector('#status');
const context = document.querySelector('#context');
const jobPreview = document.querySelector('#job-preview');
const inputGroup = document.querySelector('#input-group');
const workHistory = document.querySelector('#work-history');
const workPanel = document.querySelector('#work-panel');
const workAnnouncement = document.querySelector('#work-announcement');
const exploreSources = createSourceExplorer(document.querySelector('#source-explorer'));
const welcome = document.querySelector('#welcome');
const home = document.querySelector('#close-work');
const examples = document.querySelector('#examples');
const drawer = document.querySelector('#drawer');
const openDrawer = modal(drawer);
const content = document.querySelector('#drawer-content');
const drawerStatus = document.querySelector('#drawer-status');
const count = document.querySelector('#activity-count');
const send = document.querySelector('#send');

const names = {
  'calendar.availability': 'Book a meeting',
  'documents.find': 'Presentations',
  'telemetry.investigate': 'Investigation',
  'ci.failed_checks': 'Failed checks',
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
const workspacePath = location.pathname.replace(/\/$/, '');
const operatorSession = sessionStorage.getItem('rexy-operator');
const discussionList = document.querySelector('#discussion-list');
const discussionEmpty = document.querySelector('#discussion-empty');
const navHome = document.querySelector('#nav-home');
const navToggle = document.querySelector('#nav-toggle');
const navProfile = document.querySelector('#nav-profile');
const connectionsNav = document.querySelector('#connections-button');
const workflowsNav = document.querySelector('#workflows-button');
const workspacePage = document.querySelector('#workspace-page');
const workspaceTitle = document.querySelector('#workspace-title');
const workspaceStatus = document.querySelector('#workspace-status');
const workspaceContent = document.querySelector('#workspace-content');
const workspaceReturn = document.querySelector('#workspace-return');
const workspaceWorkflows = document.querySelector('#workspace-workflows');
const startPage = document.querySelector('.start');
let discussionVersion = 0;
let discussionSnapshot;
let openingDiscussion = 0;
let draftCheck;
let workspaceView;
let workspaceNavigation = 0;

function newIntent() {
  return crypto.randomUUID();
}

async function api(path, { method = 'GET', body, signal } = {}) {
  const options = { method, signal, headers: {} };
  if (operatorSession) options.headers['X-Rexy-Operator'] = operatorSession;
  if (body !== undefined) {
    options.headers['Content-Type'] = 'application/json';
    options.body = JSON.stringify(body);
  }
  const response = await fetch(workspacePath + path, options);
  if (response.status === 401) {
    sessionStorage.removeItem('rexy-operator');
    sessionStorage.setItem('rexy-sign-in-return', location.href);
    location.replace('/operator');
    throw new Error('Sign in to Rexy.');
  }
  if (response.status === 204) return null;
  const value = await response.json();
  if (!response.ok) throw new Error(value.error || 'The request could not be completed.');
  return value;
}

function discussionLink(key) {
  const url = new URL(location.href);
  url.searchParams.delete('view');
  url.searchParams.delete('workflow');
  if (key) url.searchParams.set('discussion', key);
  else url.searchParams.delete('discussion');
  return url;
}

function markDiscussion() {
  for (const link of discussionList.querySelectorAll('a')) {
    if (!workspaceView && link.dataset.key === work?.key) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  if (work || workspaceView) navHome.removeAttribute('aria-current');
  else navHome.setAttribute('aria-current', 'page');
  for (const [name, control] of [['connections', connectionsNav], ['workflows', workflowsNav]]) {
    if (workspaceView === name) control.setAttribute('aria-current', 'page');
    else control.removeAttribute('aria-current');
  }
}

async function openDiscussion(key) {
  const requestId = ++openingDiscussion;
  const view = await api('/work/' + encodeURIComponent(key));
  if (requestId === openingDiscussion) openWork(view.job);
}

async function loadDiscussions() {
  const requestId = ++discussionVersion;
  try {
    const discussions = await api('/discussions');
    if (requestId !== discussionVersion) return;
    const snapshot = JSON.stringify(discussions);
    if (snapshot === discussionSnapshot) return;
    discussionSnapshot = snapshot;
    const focused = discussionList.contains(document.activeElement) ? document.activeElement.dataset.key : undefined;
    discussionList.replaceChildren(...discussions.map(entry => {
      const row = element('li');
      const link = element('a', entry.title, 'discussion-link');
      link.href = discussionLink(entry.key);
      link.title = entry.title;
      link.dataset.key = entry.key;
      link.addEventListener('click', event => {
        if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        openDiscussion(entry.key).catch(error => report(error.message));
      });
      row.append(link);
      return row;
    }));
    discussionEmpty.hidden = discussions.length > 0;
    markDiscussion();
    if (focused) [...discussionList.querySelectorAll('a')].find(link => link.dataset.key === focused)?.focus();
  } catch (error) {
    if (requestId === discussionVersion) report(error.message);
  }
}

function setNavCollapsed(collapsed, remember = true) {
  document.body.classList.toggle('nav-collapsed', collapsed);
  navToggle.setAttribute('aria-expanded', String(!collapsed));
  navToggle.setAttribute('aria-label', collapsed ? 'Expand sidebar' : 'Collapse sidebar');
  navToggle.textContent = collapsed ? '›' : '‹';
  document.querySelector('#nav-content').hidden = collapsed;
  document.querySelector('#workspace-switch').hidden = collapsed;
  if (remember) localStorage.setItem('rexy-sidebar-collapsed', String(collapsed));
}

async function loadWorkspaces() {
  const directory = await api('/workspaces');
  const select = document.querySelector('#workspace-select');
  select.replaceChildren(...directory.workspaces.map(workspace => {
    const option = element('option', workspace.name);
    option.value = workspace.path;
    return option;
  }));
  select.value = workspacePath || '/';
  const name = select.selectedOptions[0]?.textContent || '';
  for (const label of document.querySelectorAll('[data-workspace-name]')) label.textContent = name;
  document.querySelector('#profile-name').textContent = directory.profile;
  document.querySelector('#sign-out').hidden = !directory.can_sign_out;
  select.addEventListener('change', () => { location.assign(select.value); });
}

function report(message = '') {
  const surface = drawer.open ? drawerStatus : workspaceView ? workspaceStatus : status;
  surface.textContent = message;
}

function updatePrompt() {
  report();
  if (work) {
    sizePrompt();
    return;
  }
  draftCheck = undefined;
  selection = undefined;
  calendar = newCalendar();
  dismissed = undefined;
  const hadResult = Boolean(currentJob);
  currentJob = undefined;
  const empty = !prompt.value.trim();
  if (empty) {
    attendee = undefined;
    card = undefined;
    presentedText = undefined;
  }
  if (empty || hadResult) renderCard();
  sizePrompt();
  preview();
}

function sizePrompt() {
  const value = prompt.value.trim();
  send.disabled = !value || Boolean(work && (!canFollowUp(work) || value === work.original || work.sending));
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
  }, text.trim() ? (refine ? 300 : 150) : 0);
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
  const viewed = jobs.find(job => job.key === currentJob);
  jobPreview.hidden = !currentJob || Boolean(viewed && scoped(viewed) && card?.card?.type === 'investigation');
  examples.hidden = Boolean(card?.card || currentJob);
  if (card?.card) {
    const type = card.card.type;
    const panel = element('article', undefined, type === lastType ? 'context-card' : 'context-card enter');
    lastType = type;
    if (type === 'meeting') panel.setAttribute('aria-label', 'Booking options');
    else if (type !== 'investigation') panel.append(element('h2', names[card.capability]));
    if (type === 'meeting') renderMeeting(panel, card.card);
    if (type === 'presentations') renderPresentations(panel, card.card);
    if (type === 'investigation') renderInvestigation(panel, card.card);
    if (type === 'failed_checks') renderChecksPreview(panel, card.card);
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
  if (!jobPreview.hidden) {
    if (viewed) jobPreview.append(activityItem(viewed));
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

function displayName(value) {
  return value ? value.charAt(0).toUpperCase() + value.slice(1) : '';
}

function signalState(source) {
  if (!source.fresh) return ['Incomplete', 'unknown'];
  return source.recovered ? ['At baseline', 'baseline'] : ['Elevated', 'elevated'];
}

function signalHeading(source) {
  const header = element('div', undefined, 'signal-heading');
  const [label, tone] = signalState(source);
  header.append(element('h3', displayName(source.service)), element('span', label, 'signal-state ' + tone));
  return header;
}

function renderInvestigation(panel, result) {
  panel.classList.add('investigation-preview');
  if (!result.scope) {
    panel.append(element('h2', 'Investigate errors'), element('p', 'Specify the environment to see current signals.', 'meta'));
    return;
  }
  const { team, environment } = result.scope;
  const header = element('header', undefined, 'preview-heading');
  header.append(element('h2', displayName(environment) + ' signals'), element('p', team, 'meta'));
  panel.append(header);

  const list = element('ul', undefined, 'preview-signals');
  for (const source of result.sources) {
    const item = element('li');
    item.append(signalHeading(source), element('p', source.summary, 'meta'));
    list.append(item);
  }
  if (list.childElementCount) panel.append(list);

  const saved = jobs.find(job => job.key === currentJob && scoped(job));
  const existing = saved && JSON.stringify(saved.plan.investigation) === JSON.stringify(result.scope);
  const footer = element('div', undefined, 'preview-footer');
  footer.append(element('span', 'Read-only', 'meta'));
  const start = button(existing ? 'View investigation' : 'Start investigation', async () => {
    if (prompt.value !== presentedText) return;
    if (existing) {
      openWork(saved);
    } else {
      start.disabled = true;
      start.textContent = 'Starting…';
      const started = await perform('/investigate', { id: intent, scope: result.scope, request: prompt.value }, { open: true });
      if (!started) {
        start.textContent = 'Start investigation';
        start.disabled = false;
      }
    }
  }, 'primary');
  start.dataset.focus = 'start';
  footer.append(start);
  panel.append(footer);
}

function sourceControl(label, records, focus, options = {}, className = 'source-link') {
  const control = button(label, () => {
    exploreSources(records, {
      ...options,
      restoreFocus: () => focusTarget(focus),
    });
  }, className);
  control.dataset.focus = focus;
  control.setAttribute('aria-haspopup', 'dialog');
  return control;
}

function focusTarget(key, root = document) {
  return [...root.querySelectorAll('[data-focus]')].find(node => node.dataset.focus === key);
}

function renderServiceSignals(panel, sources, records, heading = '', key = 'work') {
  if (!sources?.length) return;
  const section = element('section', undefined, 'work-signals');
  if (heading) section.append(element('h3', heading));
  const list = element('ul', undefined, 'signal-grid');
  for (const source of sources) {
    const item = element('li', undefined, 'signal-card');
    item.append(signalHeading(source), element('p', source.summary, 'meta'));
    const count = records.filter(record => record.service === source.service).length;
    if (count) {
      const label = count === 1 ? '1 source' : count + ' sources';
      const control = sourceControl(label, records, key + '-sources-' + source.service, { filter: source.service });
      control.setAttribute('aria-label', label + ' for ' + displayName(source.service));
      item.append(control);
    }
    list.append(item);
  }
  section.append(list);
  panel.append(section);
}

function connectCitations(body, records, section = 'findings', root = workPanel) {
  const citations = body.querySelectorAll('a[href^="#investigation-source-"]');
  for (const [index, link] of citations.entries()) {
    const id = Number(link.getAttribute('href').slice('#investigation-source-'.length));
    if (!records[id]) continue;
    const focus = section + '-citation-' + index;
    link.dataset.focus = focus;
    link.setAttribute('aria-haspopup', 'dialog');
    link.addEventListener('click', event => {
      event.preventDefault();
      exploreSources(records, { citation: id, restoreFocus: () => focusTarget(focus, root) });
    });
  }
}

function resultText(text, html) {
  if (!html) return element('p', text, 'prose');
  const body = element('div', undefined, 'markdown');
  // The server generates this HTML from filtered Markdown events.
  body.innerHTML = html;
  return body;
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
  clearDraftState();
  prompt.value = '';
  prompt.style.height = '';
  send.disabled = true;
  renderCard();
  prompt.focus();
}

function clearDraftState() {
  clearTimeout(timer);
  request?.abort();
  revision++;
  selection = undefined;
  attendee = undefined;
  calendar = newCalendar();
  card = undefined;
  presentedText = undefined;
  dismissed = undefined;
  draftCheck = undefined;
  intent = newIntent();
}

function scoped(job) {
  return Boolean(job.plan?.investigation && job.status !== 'linked');
}

function conversational(job) {
  return ['chat.respond', 'workflow.propose'].includes(job.capability);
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
  openingDiscussion++;
  if (!scoped(job) && !conversational(job)) return;
  const returning = Boolean(workspaceView);
  closeWorkspace();
  if (work?.key === job.key) {
    if (returning) home.focus({ preventScroll: true });
    return;
  }
  const prior = inputGroup.getBoundingClientRect();
  const homeDraft = work?.homeDraft ?? prompt.value;
  if (work) saveWorkDraft();
  clearTimeout(timer);
  request?.abort();
  revision++;
  if (drawer.open) drawer.close();

  const saved = workDrafts.get(job.key);
  work = {
    key: job.key, job, homeDraft, original: preserve && !submitted ? prompt.value.trim() : saved?.original,
    messageId: saved?.messageId || newIntent(), output: saved?.output || 'investigation', version: saved?.version || 'initial',
  };
  if (!preserve || submitted) prompt.value = saved?.text || '';
  prompt.placeholder = 'Follow up…';
  document.body.classList.add('work-mode');
  document.body.classList.toggle('chat-mode', conversational(job));
  for (const node of [welcome, context, examples, jobPreview]) node.hidden = true;
  for (const node of [home, workHistory, workPanel]) node.hidden = false;
  workPanel.hidden = conversational(job);
  history.replaceState(null, '', discussionLink(job.key));
  markDiscussion();
  workHistory.scrollTop = 0;
  workPanel.scrollTop = 0;
  renderWork();
  sizePrompt();
  animateComposer(prior);
  if (submitted && document.activeElement !== prompt) {
    prompt.focus({ preventScroll: true });
  } else if (!preserve) {
    home.focus({ preventScroll: true });
  }
  loadWork(work);
}

function saveWorkDraft() {
  work.controller?.abort();
  clearTimeout(work.timer);
  workDrafts.set(work.key, { text: prompt.value, original: work.original, messageId: work.messageId, output: work.output, version: work.version });
}

function closeWork() {
  openingDiscussion++;
  if (!work) return;
  const prior = inputGroup.getBoundingClientRect();
  const { homeDraft } = work;
  saveWorkDraft();
  work = undefined;
  prompt.value = homeDraft;
  prompt.placeholder = 'Ask or find something';
  report();
  workAnnouncement.textContent = '';
  document.body.classList.remove('work-mode', 'chat-mode');
  history.replaceState(null, '', discussionLink());
  markDiscussion();
  welcome.hidden = false;
  for (const node of [home, workHistory, workPanel]) node.hidden = true;
  renderCard();
  sizePrompt();
  animateComposer(prior);
  prompt.focus({ preventScroll: true });
}

const busyStates = ['received', 'queued', 'confirmed', 'starting', 'running', 'stopping'];

function canFollowUp(current) {
  return !busyStates.includes(current.job.status)
    && (current.job.status === 'completed' || Boolean(current.view?.can_follow_up));
}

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
      if (view.messages.some(message => message.id === current.pending?.id)) current.pending = undefined;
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
  if (conversational(job)) {
    renderChat(job, view);
    return;
  }
  const scope = job.plan.investigation;
  const messages = view?.messages.slice() || [];
  if (work.pending && !messages.some(message => message.id === work.pending.id)) messages.push(work.pending);
  const following = Boolean(messages.length && !messages.at(-1).reply);
  const phase = workPhase(job, view, work.sending, following);
  const announcement = phase || statusLabel(job.status);
  if (workAnnouncement.textContent !== announcement) workAnnouncement.textContent = announcement;
  const trigger = view?.trigger?.type === 'latency_alert' ? 'Latency alert · ' + view.trigger.service : '';
  const outputs = workOutputs(job, view, scope);
  const output = outputs.find(item => item.id === work.output) || outputs[0];
  const version = output.versions.find(item => item.id === work.version) || output.versions.at(-1);
  renderConversation({ job, view, scope, trigger, messages, following, phase, outputs, output, version });
  renderOutput({ job, scope, trigger, view, outputs, output, version });
}

function renderChat(job, view) {
  const nearEnd = workHistory.scrollHeight - workHistory.scrollTop - workHistory.clientHeight < 24;
  const messages = view?.messages.slice() || [];
  if (work.pending && !messages.some(message => message.id === work.pending.id)) messages.push(work.pending);
  const thread = element('ol', undefined, 'work-thread');
  thread.append(conversationTurn(view?.request || 'Conversation', 'You', answer => {
    if (view?.findings_html) answer.append(resultText('', view.findings_html));
    else if (busyStates.includes(job.status) || !view) answer.append(progressIndicator('Preparing reply'));
    else answer.append(resultText(job.detail || statusLabel(job.status)));
  }));
  for (const message of messages) {
    thread.append(conversationTurn(message.text, 'You', answer => {
      if (message.reply) answer.append(resultText(statusLabel(message.reply.status), message.reply.html));
      else answer.append(progressIndicator('Preparing reply'));
    }));
  }
  const heading = element('header', undefined, 'conversation-heading');
  heading.append(element('h2', 'Conversation'));
  workHistory.replaceChildren(heading, thread);
  if (job.capability === 'workflow.propose' && view?.workflow) {
    const workflow = view.workflow;
    const version = workflow.draft_revision;
    if (work.visibleWorkflow !== version) {
      const focused = workPanel.querySelector('.workflow-artifact button') === document.activeElement;
      work.visibleWorkflow = version;
      const artifact = element('article', undefined, 'workflow-artifact');
      const open = button('Open workflow builder', () => showWorkspace('workflows', workflow.id), 'primary');
      artifact.append(
        element('h2', workflow.definition.title),
        element('p', 'Draft v' + version, 'meta'),
        open,
      );
      workPanel.replaceChildren(artifact);
      if (focused) open.focus({ preventScroll: true });
    }
    workPanel.hidden = false;
    document.body.classList.remove('chat-mode');
  }
  if (nearEnd) workHistory.scrollTop = workHistory.scrollHeight;
  workAnnouncement.textContent = busyStates.includes(job.status) ? 'Preparing reply' : statusLabel(job.status);
}

function workOutputs(job, view, scope) {
  const messages = view?.messages || [];
  const steps = view?.steps || [];
  const firstAfter = messages.find(message => message.after != null)?.after;
  const initialSteps = steps.filter(step => firstAfter == null || step.sequence <= firstAfter);
  const read = initialSteps.findLast(step => step.kind === 'sources_checked');
  const initial = {
    id: 'initial',
    html: view?.findings_html,
    sources: view?.findings_html ? view.findings_sources : read?.sources || job.sources,
    state: view?.findings_html && (messages.length || work.pending) ? 'completed' : job.status,
    steps: initialSteps,
    at: initialSteps.at(-1)?.at,
  };
  const report = { id: 'investigation', title: displayName(scope.environment) + ' investigation', kind: 'Investigation', versions: [initial] };
  const outputs = [report];
  for (const [index, message] of messages.entries()) {
    const reply = message.reply;
    if (!reply?.output) continue;
    const through = messages.slice(index + 1).find(next => next.after != null)?.after;
    const version = {
      id: 'turn-' + message.id, html: reply.html, sources: reply.sources, at: reply.at, state: reply.status,
      steps: steps.filter(step => message.after != null && step.sequence > message.after && (through == null || step.sequence <= through)),
    };
    if (reply.output === 'investigation_revision') report.versions.push(version);
    if (reply.output === 'checklist') {
      outputs.push({ id: 'checklist-' + message.id, title: 'Remediation checklist', kind: 'Checklist', request: message.text, versions: [version] });
    }
  }
  return outputs;
}

function selectOutput(output, version) {
  work.output = output.id;
  work.version = version.id;
  renderWork();
  const title = workPanel.querySelector('#work-title');
  title?.focus({ preventScroll: true });
}

function outputLink(output, version, prefix, active) {
  const revision = output.versions.indexOf(version) + 1;
  const label = output.title + (revision > 1 ? ' · Revision ' + revision : '');
  const link = button(label, () => selectOutput(output, version), 'output-link');
  link.dataset.focus = prefix + '-' + version.id;
  if (active) link.setAttribute('aria-current', 'true');
  link.prepend(element('span', '›', 'output-link-arrow'));
  link.firstChild.setAttribute('aria-hidden', 'true');
  return link;
}

function renderConversation({ job, view, scope, trigger, messages, following, phase, outputs, output, version }) {
  const focus = workHistory.contains(document.activeElement) ? document.activeElement.dataset.focus : undefined;
  const top = workHistory.scrollTop;
  const nearEnd = workHistory.scrollHeight - top - workHistory.clientHeight < 24;
  const heading = element('header', undefined, 'conversation-heading');
  heading.append(
    element('h2', 'Conversation'),
    element('p', scope.team + ' · ' + displayName(scope.environment), 'meta'),
  );
  const thread = element('ol', undefined, 'work-thread');
  const request = view?.request || job.plan.request || trigger || 'Read-only investigation';
  const original = outputs[0].versions[0];
  const handoff = original.state === 'completed' && original.html
    ? original.sources.find(source => source.fresh && !source.recovered)?.summary || 'I’ve saved the investigation.'
    : original.state === 'needs_confirmation' ? 'Review the investigation before it starts.' : undefined;
  thread.append(conversationTurn(request, trigger ? 'Signal' : 'You', answer => {
    if (handoff) answer.append(resultText(handoff));
    if (!messages.length && phase) answer.append(progressIndicator(phase));
    if (original.html || busyStates.includes(job.status)) {
      answer.append(outputLink(outputs[0], original, 'initial-output', output === outputs[0] && version === original));
    }
  }));

  for (const message of messages) {
    thread.append(conversationTurn(message.text, 'You', (answer, header) => {
      const reply = message.reply;
      if (!reply) {
        answer.append(progressIndicator(phase || 'Waiting for reply'));
        return;
      }
      if (reply.status !== 'completed') header.append(element('span', statusLabel(reply.status), 'meta'));
      const published = reply.output === 'investigation_revision' ? outputs[0] : outputs.find(item => item.id === 'checklist-' + message.id);
      const publishedVersion = published?.versions.find(item => item.id === 'turn-' + message.id);
      if (publishedVersion) {
        answer.append(
          resultText(reply.output === 'checklist' ? 'I’ve prepared a remediation checklist.' : 'I’ve saved an updated investigation with fresh evidence.'),
          outputLink(published, publishedVersion, 'turn-output', published === output && publishedVersion === version),
        );
        return;
      }
      const records = sourceRecords(reply.sources);
      const key = 'reply-' + message.id;
      if (records.length) header.append(sourceControl('Sources · ' + records.length, records, key + '-sources'));
      if (reply.html) {
        const body = resultText('', reply.html);
        connectCitations(body, records, key, workHistory);
        answer.append(body);
      }
    }));
  }
  workHistory.replaceChildren(heading, thread);
  if (busyStates.includes(job.status) && job.status !== 'stopping' && job.status !== 'received') {
    const stop = button(following ? 'Stop reply' : 'Stop investigation', () => changeWork('stop'), 'quiet');
    stop.dataset.focus = 'stop-work';
    const current = thread.lastElementChild;
    current.append(stop);
  }
  workHistory.scrollTop = nearEnd ? workHistory.scrollHeight : top;
  if (focus) focusTarget(focus, workHistory)?.focus({ preventScroll: true });
}

function conversationTurn(text, author, content) {
  const exchange = element('li', undefined, 'work-exchange');
  const question = element('div', undefined, 'work-question');
  question.append(element('h3', author), resultText(text));
  const answer = element('div', undefined, 'work-answer');
  const header = element('header', undefined, 'work-answer-heading');
  header.append(element('h3', 'Rexy'));
  answer.append(header);
  content(answer, header);
  exchange.append(question, answer);
  return exchange;
}

function renderOutput({ job, scope, trigger, view, outputs, output, version }) {
  const key = output.id + ':' + version.id;
  const layout = outputs.map(item => [item.id, item.versions.map(revision => revision.id)]);
  const snapshot = JSON.stringify([key, version, layout, version.state === 'needs_confirmation' ? job.detail : '']);
  if (snapshot === work.outputSnapshot) return;
  const sameSelection = key === work.visibleOutput;
  const scroll = sameSelection ? workPanel.scrollTop : 0;
  const focus = workPanel.contains(document.activeElement) ? document.activeElement.dataset.focus : undefined;
  const pickerOpen = sameSelection && workPanel.querySelector('.output-picker')?.open;
  work.outputSnapshot = snapshot;
  work.visibleOutput = key;
  const report = element('div', undefined, 'work-report');
  report.dataset.kind = output.kind;
  const records = sourceRecords(version.sources);
  report.append(outputHeader(scope, outputs, output, version, pickerOpen, records));
  const body = element('div', undefined, 'work-body');
  report.append(body);
  if (version.state === 'needs_confirmation') {
    const review = element('section', undefined, 'work-card');
    review.append(element('h3', 'Review investigation'), element('p', job.detail, 'prose'));
    if (job.plan.effects.some(effect => effect.type === 'notify')) {
      review.append(element('p', 'Send a notification to the mock channel.', 'meta'));
    }
    const start = button('Confirm', () => changeWork('confirm'), 'primary');
    start.dataset.focus = 'confirm-work';
    review.append(start);
    body.append(review);
  } else {
    renderArtifact(body, job, output, version, records);
  }
  if (output.kind === 'Investigation') {
    renderWorkTrace(report, version.steps, version.id === 'initial' ? trigger : '', view?.trigger_at, job.status === 'running' && busyStates.includes(version.state));
  }
  workPanel.replaceChildren(report);
  workPanel.scrollTop = scroll;
  if (focus && sameSelection) focusTarget(focus, workPanel)?.focus({ preventScroll: true });
}

function outputHeader(scope, outputs, output, version, pickerOpen, records) {
  const header = element('header', undefined, 'work-heading');
  const heading = element('div', undefined, 'output-heading');
  const title = element('h2', output.title);
  title.id = 'work-title';
  title.dataset.focus = 'work-title';
  title.tabIndex = -1;
  const meta = [output.kind, displayName(scope.environment), version.at == null ? '' : new Date(version.at).toLocaleString()];
  heading.append(title, element('p', meta.filter(Boolean).join(' · '), 'meta'));
  const actions = element('div', undefined, 'row-actions');
  if (output.versions.length > 1) {
    const revisions = element('select', undefined, 'output-versions');
    revisions.setAttribute('aria-label', 'Report revision');
    revisions.dataset.focus = 'output-version';
    for (const [index, revision] of output.versions.entries()) {
      const choice = new Option('Revision ' + (index + 1), revision.id);
      revisions.append(choice);
    }
    revisions.value = version.id;
    revisions.addEventListener('change', () => selectOutput(output, output.versions.find(item => item.id === revisions.value)));
    actions.append(revisions);
  }
  if (outputs.length > 1) {
    const picker = element('details', undefined, 'output-picker');
    picker.open = Boolean(pickerOpen);
    const label = element('summary', 'Outputs · ' + outputs.length);
    label.dataset.focus = 'output-picker';
    const list = element('ul', undefined, 'output-options');
    for (const item of outputs) {
      const row = element('li');
      const latest = item.versions.at(-1);
      const control = button(item.title, () => {
        picker.open = false;
        selectOutput(item, latest);
      }, 'output-option');
      if (item.request) control.title = item.request;
      control.dataset.focus = 'output-option-' + item.id;
      if (item === output) control.setAttribute('aria-current', 'true');
      const caption = latest.at == null ? item.kind : item.kind + ' · ' + timelineClock.format(new Date(latest.at));
      control.append(element('span', caption, 'meta'));
      row.append(control);
      list.append(row);
    }
    picker.append(label, list);
    picker.addEventListener('keydown', event => {
      if (event.key !== 'Escape' || !picker.open) return;
      event.preventDefault();
      picker.open = false;
      label.focus();
    });
    actions.append(picker);
  }
  actions.append(statusBadge(statusLabel(version.state), version.state));
  if (records.length) {
    actions.append(sourceControl('Sources (' + records.length + ')', records, 'report-sources', {}, 'secondary'));
  }
  header.append(heading, actions);
  return header;
}

document.addEventListener('click', event => {
  const picker = workPanel.querySelector('.output-picker[open]');
  if (picker && !picker.contains(event.target)) picker.open = false;
});

const stepLabels = {
  run_started: 'Run started',
  model_requested: 'Preparing next step',
  model_retried: 'Model request retried',
  reading_sources: 'Reading connected sources',
  sources_checked: 'Sources checked',
  source_read_failed: 'Source read failed',
  run_paused: 'Run paused',
  run_ended: 'Run ended',
};

function workPhase(job, view, sending, following) {
  if (sending && !busyStates.includes(job.status)) return 'Sending follow-up';
  if (job.status === 'completed' && !view) return 'Loading findings';
  if (!busyStates.includes(job.status)) return following ? 'Loading reply' : '';
  if (job.status === 'stopping') return following ? 'Stopping reply' : 'Stopping investigation';
  if (job.status !== 'running') return 'Waiting to start';
  const latest = view?.steps.at(-1)?.kind;
  if (latest === 'reading_sources') return 'Reading connected sources';
  if (latest === 'source_read_failed') return 'Reviewing the source error';
  if (following) return 'Writing reply';
  const start = view?.steps.findLastIndex(step => step.kind === 'run_started') ?? -1;
  const checked = view?.steps.slice(Math.max(0, start)).some(step => step.kind === 'sources_checked');
  return checked ? 'Writing findings' : 'Planning the investigation';
}

function progressIndicator(phase) {
  const progress = element('p', undefined, 'work-progress');
  const indicator = element('span', undefined, 'progress-indicator');
  indicator.setAttribute('aria-hidden', 'true');
  progress.append(indicator, element('span', phase));
  return progress;
}

function renderArtifact(panel, job, output, version, records) {
  const section = element('section', undefined, 'work-card work-findings');
  const header = element('header', undefined, 'findings-heading');
  const title = output.kind === 'Checklist' ? 'Steps' : 'Findings';
  header.append(element('h3', title));
  section.append(header);
  if (version.html) {
    const body = resultText('', version.html);
    connectCitations(body, records);
    section.append(body);
  } else {
    const detail = busyStates.includes(version.state) ? 'Findings will appear as the investigation progresses.'
      : job.detail || statusLabel(version.state);
    section.append(resultText(detail));
  }
  panel.append(section);
  if (output.kind === 'Investigation') renderServiceSignals(panel, version.sources, records, 'Service signals');
}

const timelineClock = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23' });

function renderWorkTrace(panel, steps, trigger, triggerAt, live) {
  const trace = element('section', undefined, 'work-trace');
  trace.append(element('h3', 'Run timeline'));
  const events = element('ol', undefined, 'work-events');
  function append(label, at, kind, current) {
    const row = element('li', undefined, 'timeline-event');
    row.dataset.kind = kind;
    if (current) row.setAttribute('aria-current', 'step');
    row.append(element('span', label, 'timeline-label'));
    if (at != null) {
      const date = new Date(at);
      const time = element('time', timelineClock.format(date), 'meta');
      time.dateTime = date.toISOString();
      time.title = date.toLocaleString();
      row.append(time);
    }
    events.append(row);
  }
  if (trigger) append(trigger, triggerAt, 'trigger');
  let checked = false;
  for (const [index, step] of steps.entries()) {
    if (step.kind === 'run_started') checked = false;
    const label = step.kind === 'model_requested' && checked ? 'Writing findings' : stepLabels[step.kind];
    if (step.kind === 'sources_checked') checked = true;
    const current = live && index === steps.length - 1 && !['run_ended', 'run_paused'].includes(step.kind);
    append(label || displayName(step.kind.replaceAll('_', ' ')), step.at, step.kind, current);
  }
  if (events.childElementCount) trace.append(events);
  else trace.append(element('p', 'No run events yet.', 'meta'));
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
  active.pending = { id: active.messageId, text };
  renderWork();
  workHistory.scrollTop = workHistory.scrollHeight;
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
    if (work === active) {
      active.pending = undefined;
      report(error.message);
    }
  } finally {
    if (work === active) {
      active.sending = false;
      renderWork();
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
  if (job.capability === 'chat.respond' && busyStates.includes(job.status)) {
    item.append(progressIndicator(job.status === 'running' ? 'Writing the answer' : statusLabel(job.status)));
  } else {
    item.append(element('p', statusLabel(job.status), 'meta'));
  }
  if (job.detail) {
    if (scoped(job) && job.status === 'completed') {
      const signal = job.sources.find(source => !source.recovered) || job.sources.at(0);
      if (signal) item.append(element('p', signal.summary, 'meta'));
    } else {
      item.append(resultText(job.detail, job.detail_html));
    }
  }
  if (!scoped(job)) {
    const sources = job.sources.length ? job.sources : job.plan?.sources;
    renderServiceSignals(item, sources, sourceRecords(sources), '', job.key);
  }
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

function showDrawer(title, restoreFocus) {
  activeView = title;
  document.querySelector('#drawer-title').textContent = title;
  drawerStatus.textContent = '';
  content.replaceChildren();
  openDrawer({ restoreFocus });
}

function reportWorkspace(message = '') {
  workspaceStatus.textContent = message;
}

function showWorkspace(view, id) {
  openingDiscussion++;
  const url = new URL(location.href);
  url.searchParams.set('view', view);
  if (id) url.searchParams.set('workflow', id);
  else url.searchParams.delete('workflow');
  if (url.href === location.href) return;
  history.pushState(null, '', url);
  renderWorkspace(view, id);
}

function renderWorkspace(view, id) {
  workspaceView = view;
  const request = ++workspaceNavigation;
  if (drawer.open) drawer.close();
  document.body.classList.add('workspace-mode');
  startPage.hidden = true;
  workspacePage.hidden = false;
  workspaceTitle.textContent = view === 'connections' ? 'Connections' : id ? 'Workflow builder' : 'Workflows';
  workspaceWorkflows.hidden = view !== 'workflows' || !id;
  workspaceReturn.hidden = !work && !new URL(location.href).searchParams.has('discussion');
  workspaceContent.replaceChildren(progressIndicator('Loading ' + workspaceTitle.textContent.toLowerCase()));
  reportWorkspace();
  markDiscussion();
  window.scrollTo(0, 0);
  workspaceTitle.focus({ preventScroll: true });
  const show = view === 'connections' ? showConnections : id ? () => workflows.open(id) : workflows.list;
  show().catch(error => {
    if (request !== workspaceNavigation) return;
    workspaceContent.replaceChildren();
    reportWorkspace(error.message);
  });
}

function closeWorkspace({ restoreUrl = true } = {}) {
  if (!workspaceView) return;
  workspaceView = undefined;
  workspaceNavigation++;
  workspaceContent.replaceChildren();
  workspacePage.hidden = true;
  startPage.hidden = false;
  document.body.classList.remove('workspace-mode');
  if (restoreUrl) history.replaceState(null, '', discussionLink(work?.key));
  markDiscussion();
  if (work?.job.capability === 'workflow.propose') loadWork(work);
}

async function syncWorkspaceLocation() {
  const { searchParams } = new URL(location.href);
  const view = searchParams.get('view');
  const discussion = searchParams.get('discussion');
  if (view === 'workflows' || view === 'connections') {
    renderWorkspace(view, view === 'workflows' ? searchParams.get('workflow') : undefined);
  } else {
    closeWorkspace({ restoreUrl: false });
    if (discussion && discussion !== work?.key) await openDiscussion(discussion);
    else if (!discussion && work) closeWork();
    else (work ? home : prompt).focus({ preventScroll: true });
  }
}

async function showConnections() {
  const request = workspaceNavigation;
  const connection = await api('/connections');
  if (request === workspaceNavigation) renderConnections(connection);
}

function connectionCaption(connection) {
  return connection.identity === 'delegated_user' ? 'Acts with your GitHub access' : 'Acts as a GitHub installation';
}

function renderConnections(connection, focusedRepository) {
  const card = element('article', undefined, 'workspace-surface connection-card');
  const head = element('header', undefined, 'workspace-surface-heading');
  const title = element('div');
  title.append(element('h2', 'GitHub'), element('p', connectionCaption(connection), 'meta'));
  const badges = element('div', undefined, 'row-actions');
  if (connection.fixture) badges.append(statusBadge('Local fixture', 'received'));
  badges.append(statusBadge(
    connection.available ? 'Connected' : 'Unavailable',
    connection.available ? 'completed' : 'needs_review',
  ));
  head.append(title, badges);
  card.append(head);
  const layout = element('div', undefined, 'workspace-columns connection-layout');
  const access = element('section', undefined, 'workspace-pane connection-access');
  access.append(element('h3', 'Repository access'));
  const result = element('section', undefined, 'workspace-pane connection-result');
  const resultStatus = element('p', undefined, 'status');
  resultStatus.setAttribute('role', 'status');
  const resultBody = element('div');
  resultBody.setAttribute('aria-live', 'polite');
  result.append(element('h3', 'Failed checks'), resultStatus, resultBody);
  function resetResult() {
    resultStatus.textContent = '';
    resultBody.replaceChildren(element('p',
      connection.available ? 'Choose View failed checks on a repository.' : 'GitHub must be connected to read failed checks.',
      'meta',
    ));
  }
  resetResult();
  const resources = element('ul', undefined, 'connection-resources');
  let read = 0;
  let focus;
  for (const resource of connection.resources) {
    const row = element('li');
    const name = element('div', undefined, 'connection-resource');
    const identity = element('div', undefined, 'row-actions');
    identity.append(element('strong', resource.repository),
      statusBadge(resource.active ? 'Active' : 'Paused', resource.active ? 'completed' : 'received'));
    name.append(identity, element('span', 'Read failed checks', 'meta'));
    const controls = element('div', undefined, 'row-actions');
    if (resource.active && connection.available) {
      const readChecks = button('View failed checks', async () => {
        const request = ++read;
        resultStatus.textContent = 'Reading ' + resource.repository + '…';
        resultBody.replaceChildren();
        try {
          const checks = await api('/checks/failed', { method: 'POST', body: { repository: resource.repository } });
          if (request !== read || !card.isConnected) return;
          resultStatus.textContent = '';
          resultBody.replaceChildren(checkResult(checks));
        } catch (error) {
          if (request === read && card.isConnected) resultStatus.textContent = error.message;
        }
      });
      readChecks.setAttribute('aria-label', 'View failed checks for ' + resource.repository);
      controls.append(readChecks);
    }
    const change = button(resource.active ? 'Pause access' : 'Resume access', async () => {
      const changing = [...card.querySelectorAll('button')].filter(control => !control.disabled);
      const restoreFocus = document.activeElement === change;
      for (const control of changing) control.disabled = true;
      read++;
      resetResult();
      draftCheck = undefined;
      reportWorkspace();
      try {
        const updated = await api('/connections/github/grant', {
          method: 'PUT', body: { repository: resource.repository, active: !resource.active },
        });
        if (card.isConnected) {
          const stillFocused = restoreFocus && [change, document.body].includes(document.activeElement);
          renderConnections(updated, stillFocused ? resource.repository : undefined);
        }
        renderCard();
        if (!work) preview();
      } catch (error) {
        if (!card.isConnected) return;
        reportWorkspace(error.message);
        for (const control of changing) control.disabled = false;
        if (restoreFocus && document.activeElement === document.body) change.focus({ preventScroll: true });
      }
    }, 'quiet');
    change.setAttribute('aria-label', change.textContent + ' for ' + resource.repository);
    if (resource.repository === focusedRepository) focus = change;
    controls.append(change);
    row.append(name, controls);
    resources.append(row);
  }
  if (connection.resources.length) access.append(resources);
  else access.append(element('p', 'This workspace has no repository grants.', 'meta'));
  layout.append(access, result);
  card.append(layout);
  workspaceContent.replaceChildren(card);
  focus?.focus({ preventScroll: true });
}

async function previousConversation() {
  const discussion = new URL(location.href).searchParams.get('discussion');
  if (work?.key === discussion) {
    closeWorkspace();
    (workPanel.querySelector('.workflow-artifact button') || home).focus({ preventScroll: true });
    return;
  }
  try {
    if (discussion) await openDiscussion(discussion);
  } catch (error) {
    reportWorkspace(error.message);
  }
}

function renderChecksPreview(panel, preview) {
  if (preview.resources.length === 0) {
    panel.append(element('p', 'No repository grants allow this read.', 'meta'));
    return;
  }
  const options = element('div', undefined, 'row-actions');
  for (const resource of preview.resources) {
    const control = button(resource.repository, async () => {
      if (presentedText !== prompt.value) return;
      const pending = { repository: resource.repository };
      draftCheck = pending;
      renderCard();
      try {
        pending.result = await api('/checks/failed', { method: 'POST', body: { repository: resource.repository } });
      } catch (error) {
        if (draftCheck === pending) {
          draftCheck = undefined;
          report(error.message);
        }
      } finally {
        renderCard();
      }
    });
    control.dataset.focus = 'ci-' + resource.repository;
    control.disabled = draftCheck?.repository === resource.repository && !draftCheck.result;
    options.append(control);
  }
  panel.append(options);
  if (preview.resources.some(resource => resource.repository === draftCheck?.repository)) {
    if (draftCheck.result) panel.append(checkResult(draftCheck.result));
    else panel.append(progressIndicator('Reading failed checks'));
  }
}

function checkResult(result, heading = result.repository) {
  const view = element('article', undefined, 'failed-check-card');
  view.append(element('h3', heading));
  if (result.checks.length === 0) {
    view.append(element('p', 'No failed checks in this result.'));
  } else {
    const list = element('ul', undefined, 'connection-resources');
    for (const check of result.checks) {
      const row = element('li');
      const label = element('div', undefined, 'connection-resource');
      const name = check.url ? element('a', check.name) : element('strong', check.name);
      if (check.url) name.href = check.url;
      label.append(name, element('span', check.branch, 'meta'));
      row.append(label, element('span', displayName(check.status), 'signal-state failed-check-status'));
      list.append(row);
    }
    view.append(list);
  }
  return view;
}

const workflows = workflowBuilder({
  api, element, button, statusBadge, checkResult, workspacePath,
  content: workspaceContent,
  report: reportWorkspace,
  setTitle: title => { workspaceTitle.textContent = title; },
  openWorkflow: id => showWorkspace('workflows', id),
});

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
  showDrawer('Settings', () => navProfile.querySelector('summary'));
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
  const newWorkflow = /^(?:(?:please|can you|could you)\s+)*(?:draft|create|design|build|make|set up)\b[\s\S]*\b(?:workflow|automation)\b/i.test(text);
  if (!newWorkflow && card?.card && prompt.value === presentedText) {
    context.querySelector('button')?.focus();
    return;
  }
  if (await perform(newWorkflow ? '/workflows/propose' : '/chat', { id: intent, text }, { open: true })) {
    // The submitted text is in the discussion, rather than a pending Home draft.
    if (work) work.homeDraft = '';
    clearDraftState();
    currentJob = undefined;
  }
});
examples.addEventListener('click', event => {
  const text = event.target.dataset.seed;
  if (!text) return;
  prompt.value = text;
  prompt.focus();
  updatePrompt();
});
document.querySelector('#close-drawer').addEventListener('click', () => drawer.close());
drawer.addEventListener('close', () => {
  activeView = undefined;
  if (work?.job.capability === 'workflow.propose') loadWork(work);
});
document.querySelector('#activity-button').addEventListener('click', () => { showDrawer('Activity'); updateActivity(); });
connectionsNav.addEventListener('click', () => showWorkspace('connections'));
workflowsNav.addEventListener('click', () => showWorkspace('workflows'));
workspaceWorkflows.addEventListener('click', () => showWorkspace('workflows'));
workspaceReturn.addEventListener('click', previousConversation);
document.querySelector('#settings-button').addEventListener('click', () => {
  navProfile.open = false;
  showSettings();
});
document.querySelector('#sign-out').addEventListener('click', async () => {
  try {
    await api('/operator/logout', { method: 'POST' });
    sessionStorage.removeItem('rexy-operator');
    location.assign('/');
  } catch (error) {
    report(error.message);
  }
});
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

navToggle.addEventListener('click', () => setNavCollapsed(navToggle.getAttribute('aria-expanded') === 'true'));
navHome.addEventListener('click', () => {
  openingDiscussion++;
  closeWorkspace();
  if (work) closeWork();
  else prompt.focus();
});
navProfile.addEventListener('keydown', event => {
  if (event.key === 'Escape' && navProfile.open) {
    navProfile.open = false;
    navProfile.querySelector('summary').focus();
  }
});
const narrowNavigation = matchMedia('(max-width: 600px)');
const sidebarPreference = localStorage.getItem('rexy-sidebar-collapsed');
setNavCollapsed(sidebarPreference === null ? narrowNavigation.matches : sidebarPreference === 'true', false);
narrowNavigation.addEventListener('change', event => {
  if (localStorage.getItem('rexy-sidebar-collapsed') === null) setNavCollapsed(event.matches, false);
});
markDiscussion();
loadWorkspaces().catch(error => report(error.message));
loadDiscussions();
const loadLocation = () => syncWorkspaceLocation().catch(error => report(error.message));
window.addEventListener('popstate', loadLocation);
if (location.search) loadLocation();

let discussionTimer;
function refreshHistory() {
  clearTimeout(discussionTimer);
  loadDiscussions();
  if (jobs.some(job => busyStates.includes(job.status) && (scoped(job) || conversational(job)))) {
    discussionTimer = setTimeout(refreshHistory, 1000);
  }
}
function updateJobs(current) {
  jobs = current;
  const selected = work && jobs.find(job => job.key === work.key);
  if (selected && (selected.status !== work.job.status || selected.updated !== work.job.updated)) loadWork(work);
  renderCard();
  updateActivity();
  refreshHistory();
}

async function pollActivity() {
  try {
    const current = await api('/activity');
    if (JSON.stringify(current) !== JSON.stringify(jobs)) updateJobs(current);
  } catch (error) {
    if (error.message !== 'Sign in to Rexy.') report(error.message);
  }
  setTimeout(pollActivity, 1000);
}

if (operatorSession) pollActivity();
else {
  const updates = new EventSource(workspacePath + '/updates');
  updates.addEventListener('message', event => updateJobs(JSON.parse(event.data)));
}
