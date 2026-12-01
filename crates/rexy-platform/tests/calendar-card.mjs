import assert from 'node:assert/strict';
import test from 'node:test';
import { bookingSlots, newCalendar, selectTime, updateCalendar } from '../web/calendar-card.js';

const tuesday = '2026-12-01';
const thursday = '2026-12-03';
const nextTuesday = '2026-12-08';

function slot(date, time = '13:00') {
  return { id: date + '-' + time.replace(':', ''), date, time };
}

function week(dates, { attendee = 'jan-design', requested = [], multiple = requested.length > 1 } = {}) {
  return {
    attendee: { id: attendee },
    week: {
      requested_days: requested,
      book_each_date: multiple,
      today: tuesday,
      days: dates.map(date => ({ date, all_day: date + '-all-day', times: [slot(date)] })),
    },
    proposed_slots: [],
  };
}

test('one selected time is bookable without also booking the browsed date', () => {
  const calendar = newCalendar();
  const meeting = week([tuesday, thursday]);
  updateCalendar(calendar, meeting);
  assert.equal(calendar.date, tuesday);
  assert.deepEqual(bookingSlots(calendar, meeting), []);

  selectTime(calendar, meeting, slot(thursday));
  assert.deepEqual(bookingSlots(calendar, meeting), [slot(thursday)]);
  const next = week([nextTuesday]);
  updateCalendar(calendar, next);
  assert.deepEqual(bookingSlots(calendar, next), [slot(thursday)]);
  selectTime(calendar, next, slot(nextTuesday));
  assert.deepEqual(bookingSlots(calendar, next), [slot(nextTuesday)]);
});

test('All day keeps the timed choice available when switching back', () => {
  const calendar = newCalendar();
  const meeting = week([tuesday, thursday]);
  updateCalendar(calendar, meeting);
  selectTime(calendar, meeting, slot(thursday));
  calendar.allDay = true;
  assert.deepEqual(bookingSlots(calendar, meeting), []);
  const allDay = { id: tuesday + '-all-day', date: tuesday, time: 'all-day' };
  selectTime(calendar, meeting, allDay);
  assert.deepEqual(bookingSlots(calendar, meeting), [allDay]);
  calendar.allDay = false;
  assert.deepEqual(bookingSlots(calendar, meeting), [slot(thursday)]);
});

test('changing attendee rechecks the selected time and keeps it visible when unavailable', () => {
  const calendar = newCalendar();
  const meeting = week([thursday]);
  updateCalendar(calendar, meeting);
  selectTime(calendar, meeting, slot(thursday));
  const other = week([thursday], { attendee: 'jan-core' });
  other.week.days[0].times = [slot(thursday, '14:00')];
  updateCalendar(calendar, other);

  assert.deepEqual(bookingSlots(calendar, other), []);
  assert.equal(calendar.timed.get(thursday).available, false);
  assert.deepEqual(calendar.timed.get(thursday).slot, slot(thursday));
  selectTime(calendar, other, slot(thursday, '14:00'));
  assert.deepEqual(bookingSlots(calendar, other), [slot(thursday, '14:00')]);
});

test('an explicit multi-day request requires a slot for each requested date', () => {
  const calendar = newCalendar();
  const requested = [tuesday, nextTuesday];
  const meeting = week([tuesday], { requested });
  updateCalendar(calendar, meeting);
  selectTime(calendar, meeting, slot(tuesday));
  assert.deepEqual(bookingSlots(calendar, meeting), []);

  const next = week([nextTuesday], { requested });
  updateCalendar(calendar, next);
  selectTime(calendar, next, slot(nextTuesday));
  assert.deepEqual(bookingSlots(calendar, next), [slot(tuesday), slot(nextTuesday)]);
  const other = week([nextTuesday], { attendee: 'jan-core', requested });
  updateCalendar(calendar, other);
  assert.deepEqual(bookingSlots(calendar, other), []);
  assert.deepEqual([...calendar.timed.keys()], requested);
});

test('alternative dates with exact times still require choosing one slot', () => {
  const calendar = newCalendar();
  const meeting = week([tuesday, thursday], { requested: [tuesday, thursday], multiple: false });
  meeting.proposed_slots = [slot(tuesday), slot(thursday)];
  updateCalendar(calendar, meeting);
  assert.deepEqual(bookingSlots(calendar, meeting), []);
  selectTime(calendar, meeting, slot(thursday));
  assert.deepEqual(bookingSlots(calendar, meeting), [slot(thursday)]);
});
