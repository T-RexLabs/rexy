import { button, element, icon } from './ui.js';

export function newCalendar(attendee) {
  return {
    attendee, week: undefined, date: undefined, requested: [], multiple: false, edited: false,
    browsing: false, details: false, allDay: false, loading: false, error: false,
    timed: new Map(), fullDays: new Map(),
  };
}

export function dateLabel(date, options) {
  return new Intl.DateTimeFormat(undefined, { ...options, timeZone: 'UTC' }).format(new Date(date + 'T00:00:00Z'));
}

function shiftDate(date, offset) {
  const day = new Date(date + 'T00:00:00Z');
  day.setUTCDate(day.getUTCDate() + offset);
  return day.toISOString().slice(0, 10);
}

export function weekStart(date) {
  const day = new Date(date + 'T00:00:00Z').getUTCDay();
  return shiftDate(date, -((day + 6) % 7));
}

function allDaySlot(day) {
  return day.all_day ? { id: day.all_day, date: day.date, time: 'all-day' } : undefined;
}

function choicesForMode(calendar) {
  return calendar.allDay ? calendar.fullDays : calendar.timed;
}

export function selectTime(calendar, meeting, slot) {
  const chosen = choicesForMode(calendar);
  if (!calendar.multiple) chosen.clear();
  chosen.set(slot.date, { slot, attendee: meeting.attendee?.id, available: true });
  calendar.date = slot.date;
  calendar.edited = true;
}

export function updateCalendar(calendar, meeting) {
  const attendee = meeting.attendee?.id;
  if (calendar.attendee !== attendee) calendar.attendee = undefined;
  calendar.loading = false;
  calendar.error = false;
  const personResolved = meeting.personal_only || meeting.attendee;
  if (!calendar.edited) {
    calendar.requested = meeting.week.requested_days;
    calendar.multiple = meeting.week.book_each_date;
    calendar.allDay = meeting.time_hint?.period === 'all_day';
    const chosen = choicesForMode(calendar);
    chosen.clear();
    if (personResolved && (calendar.multiple || calendar.requested.length === 1)) {
      for (const slot of meeting.proposed_slots) {
        chosen.set(slot.date, { slot, attendee, available: true });
      }
    }
  }

  const days = new Map(meeting.week.days.map(day => [day.date, day]));
  for (const chosen of [calendar.timed, calendar.fullDays]) {
    for (const entry of chosen.values()) {
      const day = days.get(entry.slot.date);
      if (!day || !personResolved) continue;
      const open = entry.slot.time === 'all-day' ? day.all_day === entry.slot.id
        : day.times.some(slot => slot.id === entry.slot.id);
      entry.attendee = attendee;
      entry.available = open;
    }
  }

  const selected = choicesForMode(calendar);
  if (!days.has(calendar.date) || !calendar.edited) {
    const available = day => calendar.allDay ? day.all_day : day.times.length;
    const focus = [...selected.keys(), ...calendar.requested].find(date => days.has(date));
    calendar.date = focus || meeting.week.days.find(available)?.date
      || meeting.week.days.find(day => day.date >= meeting.week.today)?.date;
  }
}

export function bookingSlots(calendar, meeting) {
  if (calendar.loading || calendar.error || (!meeting.personal_only && !meeting.attendee)) return [];
  const chosen = choicesForMode(calendar);
  const dates = calendar.multiple ? calendar.requested : [...chosen.keys()];
  const entries = dates.map(date => chosen.get(date));
  if (entries.some(entry => !entry?.available || entry.attendee !== meeting.attendee?.id)) return [];
  return entries.map(entry => entry.slot);
}

function shortDate(date) {
  return dateLabel(date, { weekday: 'short', day: 'numeric', month: 'short' });
}

function timeLabel(slot) {
  if (slot.time === 'all-day') return 'All day';
  return slot.end ? slot.time + '–' + slot.end : slot.time;
}

export function bookingSummary({ attendee, times }, zone) {
  const summary = element('div', undefined, 'calendar-booking-summary');
  const name = attendee || 'My calendar';
  summary.append(element('p', zone ? name + ' · ' + zone.replaceAll('_', ' ') : name, 'meta'));
  const dates = element('ul', undefined, 'calendar-booking-dates');
  for (const slot of times.slice().sort((a, b) => a.date.localeCompare(b.date) || a.time.localeCompare(b.time))) {
    const day = dateLabel(slot.date, { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' });
    dates.append(element('li', day + ' · ' + timeLabel(slot)));
  }
  summary.append(dates);
  return summary;
}

function control(label, key, action, style) {
  const item = button(label, action, style);
  item.dataset.focus = key;
  return item;
}

function toggle(label, key, selected, action, style) {
  const item = control(label, key, action, style);
  item.setAttribute('aria-pressed', String(selected));
  return item;
}

function renderAttendees(panel, meeting, calendar, actions) {
  if (meeting.personal_only) return;
  if (!meeting.people.length) {
    panel.append(element('p', meeting.name ? 'No attendee matches “' + meeting.name + '”.'
      : 'Enter an attendee name.', 'meta'));
    return;
  }
  if (meeting.people.length === 1 && meeting.attendee) {
    panel.append(element('p', meeting.attendee.name + ' · ' + meeting.attendee.team, 'calendar-attendee'));
    return;
  }
  const group = element('fieldset');
  const options = element('div', undefined, 'filters');
  group.append(element('legend', meeting.attendee ? 'Attendee' : 'Choose an attendee'), options);
  for (const person of meeting.people) {
    const active = calendar.attendee || meeting.attendee?.id;
    const item = toggle(person.name + ' · ' + person.team, person.id, active === person.id, () => {
      if (!actions.editable() || calendar.loading || person.id === meeting.attendee?.id && !calendar.error) return;
      calendar.attendee = person.id;
      if (calendar.timed.size || calendar.fullDays.size) calendar.edited = true;
      const [selected] = choicesForMode(calendar).keys();
      if (!calendar.multiple && selected && weekStart(selected) !== meeting.week.start) {
        calendar.week = weekStart(selected);
      }
      actions.refresh();
    }, 'person');
    options.append(item);
  }
  panel.append(group);
}

function changeDate(calendar, meeting, date, actions) {
  if (!actions.editable() || calendar.loading) return;
  calendar.edited = true;
  calendar.date = date;
  if (weekStart(date) === meeting.week.start) {
    actions.render();
  } else {
    calendar.week = weekStart(date);
    actions.refresh();
  }
}

function renderWeek(panel, meeting, calendar, actions) {
  const { week } = meeting;
  const last = week.days.at(-1).date;
  const startOptions = { month: 'short', day: 'numeric' };
  if (week.start.slice(0, 4) !== last.slice(0, 4)) startOptions.year = 'numeric';
  const header = element('div', undefined, 'calendar-controls');
  const range = dateLabel(week.start, startOptions) + ' – ' + dateLabel(last, { ...startOptions, year: 'numeric' });
  header.append(element('h3', range));
  const nav = element('div', undefined, 'calendar-nav');
  for (const [direction, name, arrow, limit] of [
    [-1, 'Previous week', 'chevron-left', week.earliest_week],
    [1, 'Next week', 'chevron-right', week.latest_week],
  ]) {
    const move = control('', name, () => {
      if (!actions.editable() || calendar.loading) return;
      calendar.edited = true;
      calendar.week = shiftDate(week.start, direction * 7);
      actions.refresh();
    }, 'quiet calendar-arrow');
    move.setAttribute('aria-label', name);
    move.disabled = week.start === limit;
    move.append(icon(arrow));
    nav.append(move);
  }
  header.append(nav);
  panel.append(header);

  const dates = element('div', undefined, 'calendar-week');
  dates.setAttribute('role', 'group');
  dates.setAttribute('aria-label', 'Browse dates');
  for (const day of week.days) {
    const item = toggle('', 'date-' + day.date, calendar.date === day.date,
      () => changeDate(calendar, meeting, day.date, actions), 'calendar-day');
    item.append(element('span', dateLabel(day.date, { weekday: 'short' })),
      element('strong', dateLabel(day.date, { day: 'numeric' })));
    item.setAttribute('aria-label', dateLabel(day.date, { dateStyle: 'full' }));
    item.disabled = day.date < week.today;
    if (day.date === week.today) item.setAttribute('aria-current', 'date');
    dates.append(item);
  }
  dates.addEventListener('keydown', event => {
    const offset = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (!offset) return;
    const days = [...dates.querySelectorAll('button:not(:disabled)')];
    const index = days.indexOf(event.target);
    if (index < 0) return;
    event.preventDefault();
    days[index + offset]?.focus();
  });
  panel.append(dates);
}

function suggestedTimes(meeting, calendar) {
  const days = meeting.week.days.filter(day => calendar.requested.length === 0 || calendar.requested.includes(day.date));
  const options = days.map(day => calendar.allDay ? [allDaySlot(day)].filter(Boolean) : day.suggested_times);
  // Show different dates first when the request allows them.
  return [...options.map(times => times[0]).filter(Boolean), ...options.flatMap(times => times.slice(1))].slice(0, 3);
}

function renderTimes(panel, title, times, meeting, calendar, actions, showDate) {
  const group = element('fieldset', undefined, 'calendar-times');
  const options = element('div', undefined, showDate ? 'calendar-suggestions' : 'filters');
  const chosen = choicesForMode(calendar);
  group.append(element('legend', title));
  if (!times.length) {
    group.append(element('p', showDate ? 'No available times match the request. Browse availability for other options.'
      : 'No availability on this date.', 'meta'));
  } else {
    for (const slot of times) {
      const item = toggle('', 'time-' + slot.id, chosen.get(slot.date)?.slot.id === slot.id, () => {
        if (!actions.editable() || calendar.loading || calendar.error) return;
        selectTime(calendar, meeting, slot);
        actions.render();
      }, showDate ? 'calendar-suggestion' : 'slot');
      if (showDate) item.append(element('span', shortDate(slot.date), 'meta'));
      item.append(element('strong', timeLabel(slot)));
      options.append(item);
    }
    group.append(options);
  }
  panel.append(group);
}

function selectionSummary(meeting, calendar, actions) {
  const chosen = choicesForMode(calendar);
  const multiple = calendar.multiple;
  const dates = multiple ? calendar.requested : [...chosen.keys()];
  const list = element('ul', undefined, 'calendar-booking-dates');
  for (const date of dates) {
    const entry = chosen.get(date);
    const confirmed = entry?.attendee === meeting.attendee?.id;
    const row = element('li');
    const value = entry ? timeLabel(entry.slot) : 'Choose a time';
    const label = shortDate(date) + ' · ' + value;
    const issue = entry && (!confirmed ? 'Check availability' : !entry.available ? 'Time unavailable for this attendee' : '');
    if (multiple || issue) {
      const change = control(label, 'booking-' + date, () => {
        calendar.browsing = true;
        changeDate(calendar, meeting, date, actions);
      }, 'quiet');
      change.setAttribute('aria-label', label + (issue ? ', ' + issue : '') + ', change time');
      row.append(change);
    } else {
      row.append(element('strong', label));
    }
    if (issue) row.append(element('span', issue, 'meta'));
    list.append(row);
  }
  return list;
}

function renderBooking(panel, meeting, calendar, actions) {
  const slots = bookingSlots(calendar, meeting);
  const footer = element('div', undefined, 'calendar-footer');
  const summary = element('div', undefined, 'calendar-booking-summary');
  const zone = meeting.week.time_zone.replaceAll('_', ' ');
  const attendee = meeting.people.find(person => person.id === calendar.attendee)?.name
    || meeting.attendee?.name || 'My calendar';
  summary.append(element('p', attendee + ' · ' + zone, 'meta'));
  const dates = selectionSummary(meeting, calendar, actions);
  summary.append(dates.childElementCount ? dates : element('p', 'Choose a time to book.', 'meta'));
  const label = calendar.multiple ? 'Book all ' + calendar.requested.length + ' dates'
    : meeting.personal_only ? 'Book on my calendar' : 'Book meeting';
  const book = control(label, 'book', () => {
    if (actions.editable() && slots.length) actions.book(meeting, slots);
  }, 'primary');
  book.disabled = slots.length === 0;
  footer.append(summary, book);
  panel.append(footer);
}

export function renderMeeting(panel, meeting, calendar, actions) {
  panel.classList.add('calendar-card');
  if (!meeting.personal_only && !meeting.attendee && calendar.requested.length === 1) {
    panel.append(element('p', shortDate(calendar.requested[0]), 'meta'));
  }
  renderAttendees(panel, meeting, calendar, actions);
  if (calendar.loading || calendar.error) {
    const status = element('p', calendar.loading ? 'Checking availability…' : 'Availability could not be loaded.', 'meta calendar-status');
    status.setAttribute('role', 'status');
    panel.append(status);
    if (calendar.error) panel.append(control('Retry availability', 'calendar-retry', actions.refresh, 'secondary'));
  }
  if (!meeting.personal_only && !meeting.attendee) return;

  const tools = element('div', undefined, 'calendar-tools');
  const browse = control(calendar.browsing ? 'Hide availability' : 'Browse availability', 'calendar-browse', () => {
    calendar.browsing = !calendar.browsing;
    actions.render();
  }, 'secondary');
  browse.setAttribute('aria-expanded', String(calendar.browsing));
  const details = control('Event details', 'calendar-details', () => {
    calendar.details = !calendar.details;
    actions.render();
  }, 'quiet');
  details.setAttribute('aria-expanded', String(calendar.details));
  tools.append(browse, details);
  if (calendar.allDay) tools.append(element('span', 'All day', 'meta'));
  if (!calendar.allDay && meeting.time_hint?.source === 'previous') {
    tools.append(element('span', 'Time from the last occurrence', 'meta'));
  }

  const ready = !calendar.loading && !calendar.error;
  if (calendar.browsing) {
    const availability = element('section', undefined, 'calendar-availability');
    renderWeek(availability, meeting, calendar, actions);
    const day = meeting.week.days.find(day => day.date === calendar.date);
    if (day && ready) {
      const allowed = !calendar.multiple || calendar.requested.includes(day.date);
      if (allowed) {
        const times = calendar.allDay ? [allDaySlot(day)].filter(Boolean) : day.times;
        renderTimes(availability, shortDate(day.date), times, meeting, calendar, actions, false);
      } else {
        availability.append(element('p', 'Choose one of the requested dates below.', 'meta'));
      }
    }
    panel.append(tools, availability);
  } else {
    if (!calendar.multiple && ready) {
      renderTimes(panel, 'Suggested times', suggestedTimes(meeting, calendar), meeting, calendar, actions, true);
    }
    panel.append(tools);
  }
  if (calendar.details) {
    const allDay = toggle('All day', 'calendar-all-day', calendar.allDay, () => {
      if (!actions.editable()) return;
      calendar.allDay = !calendar.allDay;
      calendar.edited = true;
      actions.render();
    }, 'slot');
    panel.append(allDay);
  }
  renderBooking(panel, meeting, calendar, actions);
}
