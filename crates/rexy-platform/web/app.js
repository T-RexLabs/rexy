import { createNavigation } from './navigation.js';
import { bookingSummary, dateLabel, newCalendar, renderMeeting, updateCalendar, weekStart } from './calendar-card.js';
import { createSourceExplorer, sourceRecords } from './source-explorer.js';
import { workflowBuilder } from './workflow-builder.js';
import { button, element, icon, sectionMark, statusBadge } from './ui.js';
import { activityPage, improvementPage, needsAttention, settingsPage, workspaceIndex, workspaceOverview } from './workspace-pages.js';

const prompt = document.querySelector('#prompt');
const status = document.querySelector('#status');
const context = document.querySelector('#context');
const jobPreview = document.querySelector('#job-preview');
const inputGroup = document.querySelector('#input-group');
const workHistory = document.querySelector('#work-history');
const workPanel = document.querySelector('#work-panel');
const workAnnouncement = document.querySelector('#work-announcement');
const bookingAnnouncement = document.querySelector('#booking-announcement');
const exploreSources = createSourceExplorer(document.querySelector('#source-explorer'));
const welcome = document.querySelector('#welcome');
const home = document.querySelector('#close-work');
const examples = document.querySelector('#examples');
const count = document.querySelector('#activity-count');
const send = document.querySelector('#send');

const names = {
  'calendar.availability': 'Book a meeting',
  'calendar.prepare_brief': 'Meeting brief',
  'documents.find': 'Documents',
  'telemetry.investigate': 'Investigation',
  'ci.failed_checks': 'Failed checks',
};

let intent = newIntent();
let revision = 0;
let timer;
let request;
let selection;
let calendar = newCalendar();
let card;
let lastType;
let presentedText;
let submitting = false;
let documentFilters = {};
let selectedEvent;
let startingBrief = false;
let jobs = [];
let jobsReady = false;
let currentJob;
let booking;
let dismissed;
let work;
const workDrafts = new Map();
const workspacePath = location.pathname.replace(/\/$/, '');
const currentWorkspacePath = workspacePath || '/';
const operatorSession = sessionStorage.getItem('rexy-operator');
const discussionList = document.querySelector('#discussion-list');
const discussionEmpty = document.querySelector('#discussion-empty');
const askNav = document.querySelector('#ask-button');
const navHome = document.querySelector('#nav-home');
const navToggle = document.querySelector('#nav-toggle');
const navProfile = document.querySelector('#settings-button');
const workspaceSwitcher = document.querySelector('#workspace-switcher');
const workspaceSwitch = document.querySelector('#workspace-switch');
const workspacePicker = document.querySelector('#workspace-picker');
const workspaceChoices = document.querySelector('#workspace-choices');
const workspacesNav = document.querySelector('#workspaces-button');
const activityNav = document.querySelector('#activity-button');
const connectionsNav = document.querySelector('#connections-button');
const workflowsNav = document.querySelector('#workflows-button');
const workspacePage = document.querySelector('#workspace-page');
const workspaceTitle = document.querySelector('#workspace-title');
const workspacePageIcon = document.querySelector('#workspace-page-icon');
const workspaceStatus = document.querySelector('#workspace-status');
const workspaceContent = document.querySelector('#workspace-content');
const workspaceReturn = document.querySelector('#workspace-return');
const workspaceWorkflows = document.querySelector('#workspace-workflows');
const startPage = document.querySelector('.start');
let discussionVersion = 0;
let discussionSnapshot;
let discussions;
const navigation = createNavigation();
let draftCheck;
let workspaceView;
let workspaceName = workspacePath ? 'Workspace' : 'Personal';
let choosingWorkspaceForDraft = false;
let activity;
let overview;
let directory;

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
  if (!response.ok) throw Object.assign(new Error(value.error || 'The request could not be completed.'), { status: response.status });
  return value;
}

function discussionLink(key) {
  const url = new URL(location.href);
  url.searchParams.delete('view');
  url.searchParams.delete('workflow');
  url.searchParams.delete('entry');
  if (key) {
    url.searchParams.set('discussion', key);
  } else {
    url.searchParams.delete('discussion');
    if (workspacePath) url.searchParams.set('view', 'home');
  }
  return url;
}

function markDiscussion() {
  for (const link of discussionList.querySelectorAll('a')) {
    if (!workspaceView && link.dataset.key === work?.key) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  const active = workspaceView || (work ? '' : 'home');
  const navigation = [
    [workspacePath ? 'overview' : 'home', navHome], ['workspaces', workspacesNav], ['activity', activityNav],
    ['connections', connectionsNav], ['workflows', workflowsNav], ['settings', navProfile],
  ];
  if (workspacePath) navigation.push(['home', askNav]);
  for (const [name, control] of navigation) {
    if (active === name) control.setAttribute('aria-current', 'page');
    else control.removeAttribute('aria-current');
  }
}

function openDiscussion(key, { fromHistory = false, onError = report } = {}) {
  return navigation.openDiscussion(
    () => api('/work/' + encodeURIComponent(key)),
    job => openWork(job, { discussionLinkClicked: !fromHistory, fromHistory }),
    error => onError(error.message),
  );
}

function renderDiscussionLinks(list, className, entries) {
  const focused = list.contains(document.activeElement) ? document.activeElement.dataset.key : undefined;
  list.replaceChildren(...entries.map(entry => {
    const row = element('li');
    const link = element('a', entry.title, className);
    link.href = discussionLink(entry.key);
    link.title = entry.title;
    link.dataset.key = entry.key;
    link.addEventListener('click', event => {
      if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      openDiscussion(entry.key);
    });
    row.append(link);
    return row;
  }));
  if (focused) [...list.querySelectorAll('a')].find(link => link.dataset.key === focused)?.focus();
}

async function loadDiscussions() {
  const requestId = ++discussionVersion;
  try {
    const entries = await api('/discussions');
    if (requestId !== discussionVersion) return;
    const snapshot = JSON.stringify(entries);
    if (snapshot === discussionSnapshot) return;
    discussionSnapshot = snapshot;
    discussions = entries;
    renderDiscussionLinks(discussionList, 'discussion-link', entries);
    discussionEmpty.hidden = entries.length > 0;
    renderOverviewDiscussions();
    markDiscussion();
  } catch (error) {
    if (requestId !== discussionVersion) return;
    if (!discussions) {
      discussions = null;
      renderOverviewDiscussions();
    }
    report(error.message);
  }
}

function setNavCollapsed(collapsed, remember = true) {
  document.body.classList.toggle('nav-collapsed', collapsed);
  navToggle.setAttribute('aria-expanded', String(!collapsed));
  navToggle.setAttribute('aria-label', collapsed ? 'Expand sidebar' : 'Collapse sidebar');
  document.querySelector('#nav-content').hidden = collapsed;
  if (remember) localStorage.setItem('rexy-sidebar-collapsed', String(collapsed));
}

async function loadWorkspaces() {
  const values = await api('/workspaces');
  workspaceName = values.workspaces.find(workspace => workspace.path === currentWorkspacePath)?.name || workspaceName;
  for (const label of document.querySelectorAll('[data-workspace-name]')) label.textContent = workspaceName;
  markWorkspaceSwitch();
  document.querySelector('#profile-name').textContent = values.profile;
  document.querySelector('#profile-mark').textContent = values.profile.split(/\s+/).slice(0, 2).map(word => word[0]).join('').toUpperCase();
  if (workspaceView === 'overview') workspaceTitle.textContent = workspaceName;
  return values;
}

function markWorkspaceSwitch() {
  const label = 'Switch workspace from ' + workspaceName;
  workspaceSwitch.setAttribute('aria-label', label);
  workspaceSwitch.title = label;
}

function rememberWorkspacePage() {
  const url = new URL(location.href);
  if (url.searchParams.get('view') === 'workspaces') return;
  sessionStorage.setItem('rexy-workspace-page:' + currentWorkspacePath, currentWorkspacePath + url.search);
}

function workspaceDestination(path) {
  const saved = sessionStorage.getItem('rexy-workspace-page:' + path);
  return saved?.startsWith(path + '?') ? saved : path;
}

function closeWorkspacePicker() {
  workspacePicker.hidden = true;
  workspaceSwitch.setAttribute('aria-expanded', 'false');
}

async function openWorkspacePicker() {
  workspacePicker.hidden = false;
  workspaceSwitch.setAttribute('aria-expanded', 'true');
  const { workspaces } = await directory;
  workspaceChoices.replaceChildren(...workspaces.map(({ name, path }) => {
    const row = element('li');
    const current = path === currentWorkspacePath;
    const choice = element(current ? 'span' : 'a', undefined, 'nav-entry workspace-choice');
    choice.append(icon(current ? 'check' : 'chevron-right'), element('span', name));
    if (current) choice.setAttribute('aria-current', 'true');
    else {
      choice.href = workspaceDestination(path);
      choice.addEventListener('click', event => {
        rememberWorkspacePage();
        if (!(event.metaKey || event.ctrlKey || event.shiftKey || event.altKey)) closeWorkspacePicker();
      });
    }
    row.append(choice);
    return row;
  }));
}

function report(message = '') {
  const surface = workspaceView ? workspaceStatus : status;
  surface.textContent = message;
}

function updatePrompt() {
  report();
  const hadBooking = activeBooking();
  if (hadBooking) {
    dismissBooking();
    clearDraftState();
    renderCard();
  }
  if (work) {
    if (work.card && prompt.value !== presentedText) {
      clearDraftState();
      renderCard();
    }
    sizePrompt();
    return;
  }
  draftCheck = undefined;
  documentFilters = {};
  selectedEvent = undefined;
  selection = undefined;
  calendar = newCalendar(prompt.value.trim() ? calendar.attendee : undefined);
  dismissed = undefined;
  const hadResult = Boolean(currentJob);
  currentJob = undefined;
  const empty = !prompt.value.trim();
  if (empty) {
    card = undefined;
    presentedText = undefined;
  }
  if (empty || hadResult) renderCard();
  sizePrompt();
  preview();
}

function sizePrompt() {
  const value = prompt.value.trim();
  send.disabled = Boolean(activeBooking()) || submitting || !value || Boolean(work && (!canFollowUp(work) || value === work.original || work.sending));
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
        body: { id: intent, revision: next, text, attendee: calendar.attendee, capability: selection, refine, calendar: calendarContext() },
      });
      if (next !== revision || next === dismissed || result.revision !== next) return;
      const changed = card?.capability !== result.capability;
      const first = card === undefined;
      card = result;
      presentedText = text;
      if (result.card?.type === 'meeting') updateCalendar(calendar, result.card);
      renderCard();
      if ((changed || first) && result.card) observe('open');
      if (result.refine && !calendar.attendee && !calendar.week) preview(true);
    } catch (error) {
      if (error.name === 'AbortError' || next !== revision) return;
      if (calendar.loading) {
        calendar.loading = false;
        calendar.error = true;
        renderCard();
      } else {
        report(error.message);
      }
    }
  }, text.trim() ? (refine ? 300 : 150) : 0);
}

function observe(kind, capability = card?.capability) {
  if (!capability || !card) return;
  const values = { draft: intent, revision: card.revision, kind, capability };
  api('/feedback', { method: 'POST', body: values }).catch(() => {});
}

function renderCard() {
  const outcome = activeBooking();
  if (work && !work.card && !outcome) {
    context.hidden = true;
    return;
  }
  const focus = document.activeElement;
  const previousFocus = context.contains(focus) || jobPreview.contains(focus) ? focus.dataset.focus : undefined;
  context.replaceChildren();
  jobPreview.replaceChildren();
  context.hidden = !outcome && !card?.card;
  const viewed = jobs.find(job => job.key === currentJob);
  jobPreview.hidden = Boolean(outcome || work) || !currentJob || Boolean(viewed && scoped(viewed) && card?.card?.type === 'investigation');
  examples.hidden = Boolean(outcome || work || card?.card || currentJob);
  if (outcome) {
    renderBookingOutcome(outcome);
  } else if (card?.card) {
    const type = card.card.type;
    const panel = element('article', undefined, type === lastType ? 'context-card' : 'context-card enter');
    lastType = type;
    const marks = { meeting: 'calendar', meeting_brief: 'calendar', documents: 'records', presentations: 'slides', failed_checks: 'workflows' };
    if (type !== 'investigation') {
      const sender = card.card.sender;
      const heading = type === 'meeting' ? 'Meeting options' : type === 'presentations' ? 'Presentations' : names[card.capability];
      panel.append(suggestionHeading(marks[type], heading, sender && 'Shared by ' + sender.name));
    }
    if (type === 'meeting') renderMeeting(panel, card.card, calendar, {
      editable: () => prompt.value === presentedText && !submitting,
      render: renderCard,
      refresh: refreshAvailability,
      book: bookMeeting,
    });
    if (type === 'presentations' || type === 'documents') renderDocuments(panel, card.card);
    if (type === 'meeting_brief') renderBriefChoice(panel, card.card);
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
    if (viewed) {
      const receipt = element('article', undefined, 'context-card');
      receipt.append(element('h2', activityTitle(viewed)), element('p', statusLabel(viewed.status), 'meta'));
      activityDetails(receipt, viewed);
      jobPreview.append(receipt);
    } else jobPreview.append(element('p', 'Rexy is starting…', 'status'));
  }
  if (previousFocus) {
    const replacement = [...context.querySelectorAll('[data-focus]'), ...jobPreview.querySelectorAll('[data-focus]')]
      .find(node => node.dataset.focus === previousFocus);
    (replacement || (outcome && context.querySelector('[data-focus="booking-status"]')))
      ?.focus({ preventScroll: true });
  }
}

function suggestionHeading(mark, title, caption) {
  const header = element('header', undefined, 'preview-heading suggestion-heading');
  const identity = element('div', undefined, 'marked-heading');
  identity.append(sectionMark(mark), element('h2', title));
  header.append(identity);
  if (caption) header.append(element('p', caption, 'meta'));
  return header;
}

function calendarContext() {
  const now = new Date();
  const today = [now.getFullYear(), now.getMonth() + 1, now.getDate()].map(value => String(value).padStart(2, '0')).join('-');
  return { today, time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC', week: calendar.week };
}

function refreshAvailability() {
  calendar.loading = true;
  calendar.error = false;
  selection = card.capability;
  renderCard();
  preview();
}

async function bookMeeting(meeting, slots) {
  clearTimeout(timer);
  request?.abort();
  revision++;
  currentJob = undefined;
  const operation = {
    key: 'booking-' + intent, owner: work, draft: calendar, text: prompt.value,
    receipt: { attendee: meeting.attendee?.name || null, times: slots },
    zone: meeting.week.time_zone,
  };
  booking = operation;
  sizePrompt();
  renderCard();
  try {
    const job = await api('/book', {
      method: 'POST',
      body: {
        id: intent, person: meeting.attendee?.id, slots: slots.map(slot => slot.id),
        time_zone: operation.zone, kind: meeting.kind, receipt: operation.receipt,
      },
    });
    remember(job, { preferObserved: true });
  } catch (error) {
    if (booking === operation && !operation.job) {
      operation.issue = [400, 403, 422].includes(error.status) ? 'failed' : 'unknown';
      renderCard();
    }
  }
}

function activeBooking() {
  return booking?.owner === work ? booking : undefined;
}

function dismissBooking() {
  booking = undefined;
  bookingAnnouncement.textContent = '';
}

function observeBooking(job) {
  if (!job || booking?.key !== job.key) return;
  const previous = booking.job;
  if (previous && (previous.updated > job.updated || previous.status === 'completed')) return;
  booking.job = job;
  booking.issue = undefined;
  if (job.status !== 'completed') return;
  if (activeBooking() && calendar === booking.draft && prompt.value === booking.text) {
    clearDraftState();
    prompt.value = '';
    sizePrompt();
  }
}

async function checkBooking(operation) {
  operation.checking = true;
  renderCard();
  try {
    const path = '/activity/' + operation.key;
    let job = await api(path);
    if (canCheckBooking(job)) {
      job = await api(path + '/retry', { method: 'POST' });
    }
    remember(job);
  } catch {
    operation.issue = 'unknown';
  } finally {
    operation.checking = false;
    if (activeBooking() === operation) renderCard();
  }
}

function canCheckBooking(job) {
  return job?.status === 'needs_review' && job.detail.includes('could not confirm the outcome');
}

function chooseAnotherTime(operation) {
  dismissBooking();
  intent = newIntent();
  const first = operation.receipt.times[0];
  calendar.date = first.date;
  calendar.week = weekStart(first.date);
  calendar.browsing = true;
  calendar.edited = true;
  sizePrompt();
  refreshAvailability();
  context.querySelector('[data-focus="calendar-browse"]')?.focus({ preventScroll: true });
}

function renderBookingOutcome(operation) {
  const panel = element('article', undefined, 'context-card booking-outcome');
  const { job, issue } = operation;
  const booked = job?.status === 'completed';
  const failed = issue === 'failed' || job?.status === 'failed';
  const uncertain = issue === 'unknown' || job?.status === 'needs_review';
  const pending = operation.checking || !(booked || failed || uncertain);
  const title = booked ? 'Meeting booked' : pending ? (operation.checking ? 'Checking booking…' : 'Booking meeting…')
    : failed ? 'Could not book the selected time' : 'Booking not yet confirmed';
  const identity = element('div', undefined, 'booking-outcome-identity');
  const heading = element('h2', title);
  heading.tabIndex = -1;
  heading.dataset.focus = 'booking-status';
  identity.append(pending ? progressCompass(true) : sectionMark(booked ? 'check' : 'calendar'), heading);
  const summary = element('div', undefined, 'booking-outcome-summary');
  summary.append(identity, bookingSummary(job?.plan?.booking || operation.receipt, operation.zone));
  if (uncertain && !pending) summary.append(element('p', 'Check the booking before choosing another time.', 'meta'));
  panel.append(summary);
  const actions = element('div', undefined, 'row-actions');
  function add(label, focus, action, style) {
    const control = button(label, action, style);
    control.dataset.focus = focus;
    actions.append(control);
  }
  if (booked) {
    add('View booking', 'view-booking', () => showWorkspace('activity', operation.key), 'secondary');
    add('Dismiss', 'dismiss-booking', () => {
      dismissBooking();
      sizePrompt();
      renderCard();
      prompt.focus({ preventScroll: true });
    }, 'quiet');
  } else if (failed && !pending) {
    add('Choose another time', 'choose-booking-time', () => chooseAnotherTime(operation), 'secondary');
  } else if (uncertain && !pending && (issue === 'unknown' || canCheckBooking(job))) {
    add('Check booking status', 'check-booking', () => checkBooking(operation), 'secondary');
  }
  if (actions.childElementCount) panel.append(actions);
  context.append(panel);
  if (!workspaceView && bookingAnnouncement.textContent !== title) bookingAnnouncement.textContent = title;
}

function safeSourceLink(reference) {
  try {
    const url = new URL(reference);
    if (['https:', 'http:'].includes(url.protocol)) return url.href;
  } catch { /* A local reference can still be inspected in Rexy. */ }
}

function documentRecord(doc, id) {
  return {
    id, name: doc.title, connector: doc.source, service: doc.kind, reference: doc.reference,
    href: safeSourceLink(doc.reference), summary: doc.summary,
    sharedBy: doc.shared_by.name, activity: doc.last_opened ? 'Opened ' + doc.last_opened : 'Updated ' + doc.last_modified,
  };
}

function renderDocuments(panel, { documents, type }) {
  if (!documents.length) {
    panel.append(element('p', type === 'presentations' ? 'No matching presentations.' : 'No matching documents.', 'meta'));
    return;
  }
  const filters = element('div', undefined, 'document-filters');
  const results = element('div');
  function filter(name, title, choices) {
    const label = element('label', title);
    const select = element('select');
    select.dataset.focus = 'document-filter-' + name;
    select.append(...choices.map(([value, name]) => new Option(name, value)));
    select.value = documentFilters[name] || '';
    if (select.selectedIndex === -1) select.value = '';
    select.addEventListener('change', () => {
      documentFilters[name] = select.value;
      draw();
    });
    label.append(select);
    filters.append(label);
    return select;
  }
  const unique = (items, identify, label) => [...new Map(items.map(item => [identify(item), label(item)]))];
  const kind = filter('kind', 'Type', [['', 'All types'], ...unique(documents, doc => doc.kind, doc => displayName(doc.kind))]);
  const person = filter('person', 'Shared by', [['', 'Anyone'], ...unique(documents, doc => doc.shared_by.id, doc => doc.shared_by.name)]);
  const date = filter('date', 'Activity date', [['', 'Any date'], ...unique(documents, doc => doc.last_opened || doc.last_modified, doc => doc.last_opened || doc.last_modified)]);
  function draw() {
    const matches = documents.filter(doc => (!kind.value || doc.kind === kind.value)
      && (!person.value || doc.shared_by.id === person.value) && (!date.value || (doc.last_opened || doc.last_modified) === date.value));
    const records = matches.map(documentRecord);
    const list = element('ul', undefined, 'list suggestion-documents');
    for (const [index, doc] of matches.slice(0, 3).entries()) {
      const item = element('li');
      const text = element('div');
      const record = records[index];
      const title = element('h3');
      title.append(sourceControl(doc.title, records, 'document-' + doc.id, { citation: index, documents: true }));
      text.append(title, element('p', 'Shared by ' + record.sharedBy + ' · ' + doc.source + ' · ' + record.activity, 'meta'));
      item.append(icon(doc.kind === 'presentation' ? 'slides' : 'records'), text);
      list.append(item);
    }
    const count = element('p', matches.length ? `${matches.length} ${matches.length === 1 ? 'match' : 'matches'}` : 'No documents match these filters.', 'meta');
    count.setAttribute('role', 'status');
    const footer = element('div', undefined, 'preview-footer');
    footer.append(count);
    if (matches.length > 3) footer.append(sourceControl('Browse all matches', records, 'browse-documents', { documents: true }, 'secondary'));
    results.replaceChildren(list, footer);
  }
  draw();
  panel.append(filters, results);
}

function renderBriefChoice(panel, { events, date, time_zone }) {
  panel.append(element('p', dateLabel(date, { weekday: 'long', month: 'short', day: 'numeric' }) + ' · ' + time_zone, 'meta'));
  if (!events.length) {
    panel.append(element('p', 'No meetings on this date. Try another date.'));
    return;
  }
  const list = element('div', undefined, 'brief-meetings');
  list.setAttribute('role', 'group');
  list.setAttribute('aria-label', 'Choose a meeting');
  for (const event of events) {
    const option = button(event.title, () => {
      selectedEvent = event.id;
      renderCard();
    }, 'secondary brief-meeting');
    option.dataset.focus = 'meeting-brief-' + event.id;
    option.setAttribute('aria-pressed', String(event.id === selectedEvent));
    option.append(element('span', `${event.start}–${event.end}`, 'meta'));
    list.append(option);
  }
  const prepare = button(startingBrief ? 'Starting…' : 'Prepare brief', async () => {
    if (prompt.value !== presentedText || startingBrief) return;
    startingBrief = true;
    renderCard();
    try {
      if (await perform('/meeting-brief', { id: intent, text: prompt.value.trim(), event: selectedEvent, date, time_zone }, { open: true })) {
        work.homeDraft = '';
        clearDraftState();
        currentJob = undefined;
      }
    } finally {
      startingBrief = false;
      if (!work) renderCard();
    }
  }, 'primary');
  prepare.disabled = startingBrief || !events.some(event => event.id === selectedEvent);
  prepare.dataset.focus = 'prepare-brief';
  const footer = element('div', undefined, 'preview-footer');
  footer.append(element('span', 'Read-only', 'meta'), prepare);
  panel.append(list, footer);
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
    panel.append(suggestionHeading('activity', 'Investigate errors'), element('p', 'Specify the environment to see current signals.', 'meta'));
    return;
  }
  const { team, environment } = result.scope;
  panel.append(suggestionHeading('activity', displayName(environment) + ' signals', team));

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
    if (options.open) openWork(job, { preserve: true, submitted: true });
    remember(job);
    report();
    return true;
  } catch (error) {
    report(error.message);
    return false;
  }
}

function remember(job, { preferObserved = false } = {}) {
  if (preferObserved) job = jobs.find(item => item.key === job.key) || job;
  jobs = [job, ...jobs.filter(item => item.key !== job.key)];
  observeBooking(job);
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
  calendar = newCalendar();
  card = undefined;
  presentedText = undefined;
  dismissed = undefined;
  draftCheck = undefined;
  documentFilters = {};
  selectedEvent = undefined;
  intent = newIntent();
  if (work) work.card = false;
}

function scoped(job) {
  return Boolean(job.plan?.investigation && job.status !== 'linked');
}

function conversational(job) {
  return ['chat.respond', 'workflow.propose', 'calendar.prepare_brief'].includes(job.capability);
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

function openWork(job, { preserve = false, submitted = false, discussionLinkClicked = false, fromHistory = false } = {}) {
  navigation.begin();
  if (!scoped(job) && !conversational(job)) return;
  const returning = Boolean(workspaceView);
  closeWorkspace({ restoreUrl: false });
  const url = discussionLink(job.key);
  if (!fromHistory && url.href !== location.href) {
    if (returning || discussionLinkClicked) {
      history.pushState(null, '', url);
    } else {
      history.replaceState(null, '', url);
    }
  }
  if (work?.key === job.key) {
    if (returning) {
      home.focus({ preventScroll: true });
    }
    return;
  }
  const prior = inputGroup.getBoundingClientRect();
  const homeDraft = work?.homeDraft ?? (activeBooking() ? '' : prompt.value);
  if (activeBooking()) dismissBooking();
  if (work?.card) clearDraftState();
  if (work) saveWorkDraft();
  clearTimeout(timer);
  request?.abort();
  revision++;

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

function closeWork({ fromHistory = false } = {}) {
  navigation.begin();
  if (!work) return;
  const prior = inputGroup.getBoundingClientRect();
  const { homeDraft } = work;
  const hadCard = work.card;
  if (activeBooking()) dismissBooking();
  if (hadCard) clearDraftState();
  saveWorkDraft();
  work = undefined;
  prompt.value = homeDraft;
  prompt.placeholder = 'Ask or find something';
  report();
  workAnnouncement.textContent = '';
  document.body.classList.remove('work-mode', 'chat-mode');
  if (!fromHistory) {
    history.replaceState(null, '', discussionLink());
  }
  markDiscussion();
  welcome.hidden = false;
  for (const node of [home, workHistory, workPanel]) node.hidden = true;
  renderCard();
  if (hadCard && homeDraft.trim()) preview();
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
    if (view?.brief) {
      answer.append(resultText(job.detail), button('Open meeting brief', () => {
        workPanel.querySelector('#work-title')?.focus();
      }, 'output-link'));
    } else if (view?.findings_html) answer.append(resultText('', view.findings_html));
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
  if (view?.brief) {
    if (!work.visibleBrief) {
      renderMeetingBrief(view.brief);
      work.visibleBrief = true;
    }
    workPanel.hidden = false;
    document.body.classList.remove('chat-mode');
  }
  if (workspacePath && job.capability === 'workflow.propose' && view?.workflow) {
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

function renderMeetingBrief({ event, time_zone, documents, notes }) {
  const report = element('article', undefined, 'work-report');
  const header = element('header', undefined, 'work-heading');
  const title = element('h2', event.title);
  title.id = 'work-title';
  title.tabIndex = -1;
  const metadata = element('div', undefined, 'output-heading');
  const date = dateLabel(event.date, { weekday: 'long', month: 'short', day: 'numeric' });
  metadata.append(title, element('p', `Meeting brief · ${date} · ${event.start}–${event.end} · ${time_zone}`, 'meta'));
  const related = documents.map(documentRecord);
  const records = [
    { name: event.title, connector: 'Calendar', service: '', reference: event.reference, summary: event.agenda },
    ...related,
    ...notes.map((note, index) => ({ name: 'Decision ' + (index + 1), connector: note.source, service: '', reference: note.reference, summary: note.text })),
  ].map((record, id) => ({ ...record, id, href: safeSourceLink(record.reference) }));
  header.append(metadata, sourceControl('Sources · ' + records.length, records, 'brief-sources'));
  const body = element('div', undefined, 'work-body');
  function section(label) {
    const section = element('section', undefined, 'work-card brief-section');
    section.append(element('h3', label));
    body.append(section);
    return section;
  }
  section('Agenda').append(element('p', event.agenda || 'The calendar event has no agenda.', 'prose'));
  section('Attendees').append(element('p', event.attendees.map(person => person.name).join(', ') || 'No attendees listed.', 'prose'));
  const decisions = section('Recent decisions');
  if (!notes.length) decisions.append(element('p', 'No related decisions found.', 'meta'));
  for (const [index, note] of notes.entries()) {
    decisions.append(element('p', note.text, 'prose'), sourceControl(note.source, records, 'brief-note-' + index, { citation: index + related.length + 1 }));
  }
  const files = section('Related documents');
  if (!related.length) files.append(element('p', 'No linked documents found.', 'meta'));
  else {
    const list = element('ul', undefined, 'list suggestion-documents');
    for (const record of related) {
      const row = element('li');
      const content = element('div');
      content.append(sourceControl(record.name, related, 'brief-file-' + record.id, { citation: record.id, documents: true }), element('p', record.connector, 'meta'));
      row.append(icon('records'), content);
      list.append(row);
    }
    files.append(list);
  }
  report.append(header, body);
  workPanel.replaceChildren(report);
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
  link.prepend(icon('chevron-right'));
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
  progress.append(progressCompass(true), element('span', phase));
  return progress;
}

function progressCompass(active) {
  const compass = element('span', undefined, 'progress-compass');
  compass.setAttribute('aria-hidden', 'true');
  if (active) compass.dataset.active = '';
  return compass;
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
  const title = element('h3', 'Run timeline');
  title.prepend(progressCompass(live));
  trace.append(title);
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
    const result = await api('/work/' + active.key + '/messages', {
      method: 'POST', body: messagePayload(active.messageId, text),
    });
    if (result.card) {
      if (work === active) {
        active.pending = undefined;
        if (prompt.value === text) {
          active.card = true;
          showSubmittedCard(result, text);
        }
      }
      return;
    }
    const job = result;
    remember(job);
    if (work !== active) return;
    active.job = job;
    active.messageId = newIntent();
    if (prompt.value === text) {
      clearDraftState();
      prompt.value = '';
      renderCard();
    }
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

function messagePayload(id, text) {
  return { id, text, revision, attendee: calendar.attendee, calendar: calendarContext() };
}

function showSubmittedCard(result, text) {
  card = result;
  presentedText = text;
  selection = result.capability;
  if (result.card.type === 'meeting') updateCalendar(calendar, result.card);
  renderCard();
  context.querySelector('button:not(:disabled)')?.focus();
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

function activityTitle(job) {
  if (job.title === 'Rexy investigation' && job.plan?.investigation?.environment) {
    return displayName(job.plan.investigation.environment) + ' investigation';
  }
  return job.title;
}

function activityDetails(item, job) {
  if (['calendar.book', 'calendar.book_event'].includes(job.capability)) {
    const zone = job.plan?.effects.find(effect => effect.type === 'book_event')?.time_zone;
    if (job.plan?.booking) item.append(bookingSummary(job.plan.booking, zone));
    else if (job.status === 'completed') item.append(element('p', 'Meeting booked.'));
    if (job.status === 'failed') item.append(element('p', 'Could not book the selected time.', 'meta'));
    if (busyStates.includes(job.status)) item.append(progressIndicator('Checking the booking'));
    if (canCheckBooking(job)) {
      item.append(element('p', 'The calendar has yet to confirm this booking.', 'meta'));
      const check = button('Check booking status', async () => {
        check.disabled = true;
        try {
          remember(await api('/activity/' + job.key + '/retry', { method: 'POST' }));
        } catch (error) {
          reportWorkspace(error.message);
        } finally {
          check.disabled = false;
        }
      });
      check.dataset.focus = job.key + '-retry';
      item.append(check);
    }
    return;
  }
  if (job.capability === 'chat.respond' && busyStates.includes(job.status)) {
    item.append(progressIndicator(job.status === 'running' ? 'Writing the answer' : statusLabel(job.status)));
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
    const open = button('View investigation', () => openWork(job), 'primary');
    open.dataset.focus = job.key + '-open';
    item.append(open);
    return;
  }
  if (conversational(job)) {
    const open = button('View conversation', () => openWork(job));
    open.dataset.focus = job.key + '-open';
    item.append(open);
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
}

function updateActivity() {
  const unread = jobs.filter(needsAttention).length;
  count.hidden = unread === 0;
  count.textContent = unread;
  const attention = unread === 1 ? '1 item needs attention' : unread + ' items need attention';
  activityNav.setAttribute('aria-label', unread ? 'Activity, ' + attention : 'Activity');
  if (workspaceView === 'activity') activity?.update(jobs, jobsReady);
  overview?.updateQueue(jobs);
}

function reportWorkspace(message = '') {
  workspaceStatus.textContent = message;
}

function showWorkspace(view, id) {
  const url = new URL(location.href);
  url.searchParams.set('view', view);
  url.searchParams.delete('workflow');
  url.searchParams.delete('entry');
  if (id) url.searchParams.set(view === 'activity' ? 'entry' : 'workflow', id);
  if (url.href === location.href) return;
  if (view === 'workspaces') rememberWorkspacePage();
  history.pushState(null, '', url);
  renderWorkspace(view, id);
}

function renderWorkspace(view, id) {
  workspaceView = view;
  overview = undefined;
  const current = navigation.begin();
  document.body.classList.add('workspace-mode');
  startPage.hidden = true;
  workspacePage.hidden = false;
  workspacePage.dataset.view = view;
  const headings = {
    connections: ['Connections', 'connections'], workflows: [id ? 'Workflow builder' : 'Workflows', 'workflows'],
    activity: ['Activity', 'activity'], settings: ['Settings', 'settings'], workspaces: ['Workspaces', 'workspaces'],
    overview: [workspaceName || 'Workspace', 'harbor'],
  };
  const [title, mark] = headings[view];
  workspaceTitle.textContent = title;
  workspacePageIcon.setAttribute('href', '#icon-' + mark);
  workspaceWorkflows.hidden = view !== 'workflows' || !id;
  workspaceReturn.hidden = !new URL(location.href).searchParams.has('discussion');
  workspaceContent.replaceChildren(progressIndicator('Loading ' + workspaceTitle.textContent.toLowerCase()));
  reportWorkspace();
  markDiscussion();
  window.scrollTo(0, 0);
  workspaceTitle.focus({ preventScroll: true });
  const pages = {
    connections: showConnections,
    workflows: id ? () => workflows.open(id) : workflows.list,
    activity: () => showActivity(id),
    settings: showSettings,
    workspaces: showWorkspaceIndex,
    overview: showWorkspaceOverview,
  };
  Promise.resolve().then(() => {
    if (current()) {
      return pages[view]();
    }
  }).catch(error => {
    if (!current()) {
      return;
    }
    workspaceContent.replaceChildren();
    reportWorkspace(error.message);
  });
}

function closeWorkspace({ restoreUrl = true } = {}) {
  if (!workspaceView) return;
  workspaceView = undefined;
  overview = undefined;
  navigation.begin();
  workspaceContent.replaceChildren();
  workspacePage.hidden = true;
  startPage.hidden = false;
  document.body.classList.remove('workspace-mode');
  if (restoreUrl) history.replaceState(null, '', discussionLink(work?.key));
  markDiscussion();
  if (work?.job.capability === 'workflow.propose') loadWork(work);
}

async function syncWorkspaceLocation() {
  navigation.begin();
  const { searchParams } = new URL(location.href);
  const view = searchParams.get('view');
  const discussion = searchParams.get('discussion');
  if (view === 'workflows' && !workspacePath) {
    const url = new URL(location.href);
    url.searchParams.set('view', 'workspaces');
    url.searchParams.delete('workflow');
    history.replaceState(null, '', url);
    renderWorkspace('workspaces');
  } else if (['workspaces', 'connections', 'activity', 'settings'].includes(view) ||
      workspacePath && ['workflows', 'overview'].includes(view)) {
    const id = view === 'workflows' ? searchParams.get('workflow') : view === 'activity' ? searchParams.get('entry') : undefined;
    renderWorkspace(view, id);
  } else if (workspacePath && !view && !discussion) {
    renderWorkspace('overview');
  } else {
    closeWorkspace({ restoreUrl: false });
    if (discussion && discussion !== work?.key) {
      await openDiscussion(discussion, { fromHistory: true });
    } else if (!discussion && work) {
      closeWork({ fromHistory: true });
    } else {
      (work ? home : prompt).focus({ preventScroll: true });
    }
  }
}

function showComposer() {
  navigation.begin();
  const url = discussionLink();
  if (url.href !== location.href) history.pushState(null, '', url);
  closeWorkspace({ restoreUrl: false });
  if (work) closeWork();
  else prompt.focus({ preventScroll: true });
}

async function showActivity(id) {
  const request = navigation.visit;
  if (id === 'improvements' && workspacePath) {
    const initial = await api('/improvements');
    if (request !== navigation.visit) return;
    workspaceContent.replaceChildren(improvementPage({
      initial,
      save: body => api('/improvements', { method: 'POST', body }),
      openActivity: () => showWorkspace('activity'),
    }));
    return;
  }
  activity ??= activityPage({
    titleOf: activityTitle,
    statusLabel, isPending: job => busyStates.includes(job.status),
    renderDetails: activityDetails, report: reportWorkspace,
    openImprovements: workspacePath ? () => showWorkspace('activity', 'improvements') : undefined,
  });
  workspaceContent.replaceChildren(activity.root);
  if (id) activity.select(id);
  activity.update(jobs, jobsReady);
  if (!jobsReady) {
    const snapshot = await api('/activity');
    if (!jobsReady) updateJobs(snapshot);
  }
}

async function showWorkspaceIndex() {
  const request = navigation.visit;
  const values = await directory;
  if (request !== navigation.visit) return;
  workspaceContent.replaceChildren(workspaceIndex({
    entries: values.workspaces.filter(workspace => workspace.path !== '/'),
    current: workspacePath,
    workflowDraft: choosingWorkspaceForDraft ? prompt.value.trim() : '',
  }));
}

async function showWorkspaceOverview() {
  const page = workspaceOverview({
    openActivity: id => showWorkspace('activity', id),
    openWorkflow: id => showWorkspace('workflows', id),
    openConnections: () => showWorkspace('connections'),
    titleOf: activityTitle,
    statusLabel, isPending: job => busyStates.includes(job.status), connectionCaption,
  });
  overview = page;
  workspaceContent.replaceChildren(page.root);
  page.updateQueue(jobsReady ? jobs : undefined);
  page.updateWorkflows();
  page.updateConnections();
  renderOverviewDiscussions();

  const [workflows, connection, activity] = await Promise.allSettled([
    api('/workflows'), api('/connections'), jobsReady ? undefined : api('/activity'),
  ]);
  if (!page.root.isConnected) return;
  page.updateWorkflows(workflows.status === 'fulfilled' ? workflows.value : null);
  page.updateConnections(connection.status === 'fulfilled' ? connection.value : null);
  if (!jobsReady) {
    if (activity.status === 'fulfilled') updateJobs(activity.value);
    else page.updateQueue(null);
  }
}

function renderOverviewDiscussions() {
  if (!overview) return;
  renderDiscussionLinks(overview.discussionList, 'directory-row', discussions?.slice(0, 3) || []);
  overview.discussionMessage.hidden = Boolean(discussions?.length);
  overview.discussionMessage.textContent = discussions === undefined ? 'Loading discussions…' :
    discussions === null ? 'Discussions are unavailable.' : 'No discussions yet.';
}

async function showConnections() {
  const request = navigation.visit;
  const connection = await api('/connections');
  if (request === navigation.visit) renderConnections(connection);
}

function connectionCaption(connection) {
  if (new Set(connection.resources.map(resource => resource.connection)).size > 1) return 'Repository access across connected accounts';
  return connection.identity === 'delegated_user' ? 'Uses your GitHub account' : 'Uses the workspace’s GitHub installation';
}

function renderConnections(connection, focusedRepository) {
  const card = element('article', undefined, 'workspace-surface connection-card');
  const head = element('header', undefined, 'workspace-surface-heading');
  const identity = element('div', undefined, 'marked-heading');
  const title = element('div');
  title.append(element('h2', 'GitHub'), element('p', connectionCaption(connection), 'meta'));
  identity.append(sectionMark('connections'), title);
  const badges = element('div', undefined, 'row-actions');
  if (connection.fixture) badges.append(statusBadge('Simulation', 'received'));
  badges.append(statusBadge(
    connection.available ? 'Connected' : 'Unavailable',
    connection.available ? 'completed' : 'needs_review',
  ));
  head.append(identity, badges);
  card.append(head);
  const access = element('section', undefined, 'workspace-pane connection-access');
  access.append(element('h3', 'Repository grants'), element('p', 'Permission · Read failed checks', 'meta'));
  const result = element('section', undefined, 'workspace-pane connection-test');
  const resultHeading = element('header', undefined, 'marked-heading connection-result-heading');
  const resultTitle = element('h3', 'Access test');
  resultHeading.append(icon('records'), resultTitle);
  const resultStatus = element('p', undefined, 'status');
  resultStatus.setAttribute('role', 'status');
  const resultBody = element('div');
  resultBody.setAttribute('aria-live', 'polite');
  result.append(resultHeading, resultStatus, resultBody);
  function resetResult() {
    result.hidden = true;
    resultStatus.textContent = '';
    resultBody.replaceChildren();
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
    name.append(identity);
    if (resource.connection && resource.connection !== 'github') {
      name.append(element('p', resource.connection.replace(/^github:/, '') + (resource.simulation ? ' · Simulation' : ''), 'meta'));
    }
    const controls = element('div', undefined, 'row-actions');
    if (resource.active && resource.available && connection.available) {
      const readChecks = button('Test read', async () => {
        const request = ++read;
        result.hidden = false;
        resultTitle.textContent = 'Access test · ' + resource.repository;
        resultStatus.textContent = 'Reading ' + resource.repository + '…';
        resultBody.replaceChildren();
        try {
          const checks = await api('/checks/failed', { method: 'POST', body: { repository: resource.repository, connection: resource.connection } });
          if (request !== read || !card.isConnected) return;
          resultStatus.textContent = 'Read succeeded.';
          resultBody.replaceChildren(checks.checks.length ? checkResult(checks, 'Failed checks') :
            element('p', 'No failed checks in this result.', 'meta'));
        } catch (error) {
          if (request === read && card.isConnected) resultStatus.textContent = error.message;
        }
      });
      readChecks.setAttribute('aria-label', 'Test read for ' + resource.repository);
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
          method: 'PUT', body: { repository: resource.repository, connection: resource.connection, active: !resource.active },
        });
        if (card.isConnected) {
          const stillFocused = restoreFocus && [change, document.body].includes(document.activeElement);
          renderConnections(updated, stillFocused ? resource : undefined);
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
    if (resource.repository === focusedRepository?.repository && resource.connection === focusedRepository.connection) focus = change;
    controls.append(change);
    row.append(name, controls);
    resources.append(row);
  }
  if (connection.resources.length) access.append(resources);
  else access.append(element('p', 'This workspace has no repository grants.', 'meta'));
  card.append(access, result);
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
  if (discussion) {
    await openDiscussion(discussion, { onError: reportWorkspace });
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
      const pending = { repository: resource.repository, connection: resource.connection };
      draftCheck = pending;
      renderCard();
      try {
        pending.result = await api('/checks/failed', { method: 'POST', body: { repository: resource.repository, connection: resource.connection } });
      } catch (error) {
        if (draftCheck === pending) {
          draftCheck = undefined;
          report(error.message);
        }
      } finally {
        renderCard();
      }
    });
    control.dataset.focus = 'ci-' + resource.connection + '-' + resource.repository;
    control.disabled = draftCheck?.repository === resource.repository && draftCheck.connection === resource.connection && !draftCheck.result;
    options.append(control);
  }
  panel.append(options);
  if (preview.resources.some(resource => resource.repository === draftCheck?.repository && resource.connection === draftCheck.connection)) {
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
  askRexy: showComposer,
});

async function showSettings() {
  const request = navigation.visit;
  const [values, account] = await Promise.all([api('/settings'), directory]);
  if (request !== navigation.visit) return;
  const page = settingsPage({
    api, values, account, names,
    report: reportWorkspace,
    refresh: async focus => {
      if (request !== navigation.visit) return;
      try {
        await showSettings();
        if (request === navigation.visit) {
          focusTarget(focus, workspaceContent)?.focus();
        }
      } catch (error) {
        if (request === navigation.visit) {
          reportWorkspace(error.message);
        }
      }
    },
  });
  workspaceContent.replaceChildren(page);
}

prompt.addEventListener('input', updatePrompt);
function dismissCard() {
  if (!card?.card || work && !work.card) return;
  if (!work) observe('dismiss');
  dismissed = revision;
  card = undefined;
  if (work) work.card = false;
  renderCard();
}

context.addEventListener('keydown', event => {
  if (event.key === 'Escape') {
    dismissCard();
    prompt.focus({ preventScroll: true });
  }
});
prompt.addEventListener('keydown', event => {
  if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
    event.preventDefault();
    if (!send.disabled) document.querySelector('#composer').requestSubmit();
  }
  if (event.key === 'Escape') dismissCard();
});
document.querySelector('#composer').addEventListener('submit', async event => {
  event.preventDefault();
  const text = prompt.value;
  if (send.disabled) return;
  if (work) {
    await sendFollowUp(text);
    return;
  }
  const newWorkflow = /^(?:(?:please|can you|could you)\s+)*(?:draft|create|design|build|make|set up)\b[\s\S]*\b(?:workflow|automation)\b/i.test(text);
  if (newWorkflow && !workspacePath) {
    choosingWorkspaceForDraft = true;
    showWorkspace('workspaces');
    return;
  }
  observe('submit');
  clearTimeout(timer);
  request?.abort();
  const submitted = ++revision;
  const sentIntent = intent;
  submitting = true;
  context.inert = true;
  sizePrompt();
  try {
    const result = await api('/chat', {
      method: 'POST', body: { ...messagePayload(intent, text), workflow: newWorkflow },
    });
    if (result.card) {
      if (revision === submitted && !work && !workspaceView) {
        context.inert = false;
        showSubmittedCard(result, text);
      }
    } else {
      const current = revision === submitted && !work && !workspaceView;
      if (current) {
        openWork(result, { preserve: true, submitted: true });
        if (work) work.homeDraft = '';
        clearDraftState();
        currentJob = undefined;
      } else if (intent === sentIntent) {
        intent = newIntent();
      }
      remember(result);
    }
  } catch (error) {
    if (revision === submitted) report(error.message);
  } finally {
    submitting = false;
    context.inert = false;
    sizePrompt();
  }
});
examples.addEventListener('click', event => {
  const text = event.target.closest('button[data-seed]')?.dataset.seed;
  if (!text) return;
  prompt.value = text;
  prompt.focus();
  updatePrompt();
});
activityNav.addEventListener('click', () => showWorkspace('activity'));
connectionsNav.addEventListener('click', () => showWorkspace('connections'));
workflowsNav.addEventListener('click', () => showWorkspace('workflows'));
workspaceSwitch.addEventListener('click', () => {
  if (workspacePicker.hidden) openWorkspacePicker().catch(error => report(error.message));
  else closeWorkspacePicker();
});
workspaceSwitcher.addEventListener('keydown', event => {
  if (event.key !== 'Escape' || workspacePicker.hidden) return;
  event.preventDefault();
  closeWorkspacePicker();
  workspaceSwitch.focus();
});
workspaceSwitcher.addEventListener('focusout', event => {
  if (!workspaceSwitcher.contains(event.relatedTarget)) closeWorkspacePicker();
});
document.addEventListener('pointerdown', event => {
  if (!workspacePicker.hidden && !workspaceSwitcher.contains(event.target)) closeWorkspacePicker();
});
workspacesNav.addEventListener('click', () => {
  closeWorkspacePicker();
  const choosing = choosingWorkspaceForDraft;
  choosingWorkspaceForDraft = false;
  if (workspaceView === 'workspaces') {
    if (choosing) renderWorkspace('workspaces');
    else workspaceTitle.focus({ preventScroll: true });
  } else showWorkspace('workspaces');
});
workspaceWorkflows.addEventListener('click', () => showWorkspace('workflows'));
askNav.addEventListener('click', showComposer);
workspaceReturn.addEventListener('click', previousConversation);
navProfile.addEventListener('click', () => showWorkspace('settings'));
navToggle.addEventListener('click', () => setNavCollapsed(navToggle.getAttribute('aria-expanded') === 'true'));
navHome.addEventListener('click', () => workspacePath ? showWorkspace('overview') : showComposer());

if (workspacePath) {
  document.body.classList.add('shared-context');
  askNav.hidden = false;
  navHome.querySelector('.nav-copy').textContent = 'Overview';
  navHome.setAttribute('aria-label', 'Overview');
  navHome.title = 'Overview';
  workflowsNav.hidden = false;
  document.querySelector('#workspace-switch [data-workspace-name]').textContent = workspaceName;
  markWorkspaceSwitch();
}

const narrowNavigation = matchMedia('(max-width: 600px)');
const sidebarPreference = localStorage.getItem('rexy-sidebar-collapsed');
setNavCollapsed(sidebarPreference === null ? narrowNavigation.matches : sidebarPreference === 'true', false);
narrowNavigation.addEventListener('change', event => {
  if (localStorage.getItem('rexy-sidebar-collapsed') === null) setNavCollapsed(event.matches, false);
});
markDiscussion();
directory = loadWorkspaces();
directory.catch(error => report(error.message));
loadDiscussions();
const loadLocation = () => syncWorkspaceLocation().catch(error => report(error.message));
window.addEventListener('popstate', loadLocation);
if (location.search || workspacePath) loadLocation();
if (workspacePath && new URL(location.href).searchParams.get('view') === 'home') {
  const key = 'rexy-workflow-draft:' + workspacePath;
  const draft = sessionStorage.getItem(key);
  sessionStorage.removeItem(key);
  if (draft) {
    prompt.value = draft;
    updatePrompt();
    prompt.focus({ preventScroll: true });
  }
}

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
  jobsReady = true;
  if (booking) observeBooking(jobs.find(job => job.key === booking.key));
  const selected = work && jobs.find(job => job.key === work.key);
  if (selected && (selected.status !== work.job.status || selected.updated !== work.job.updated)) loadWork(work);
  renderCard();
  updateActivity();
  refreshHistory();
}

async function pollActivity() {
  try {
    const current = await api('/activity');
    if (!jobsReady || JSON.stringify(current) !== JSON.stringify(jobs)) updateJobs(current);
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
