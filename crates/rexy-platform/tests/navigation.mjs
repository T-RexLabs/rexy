import assert from 'node:assert/strict';
import test from 'node:test';
import { createNavigation } from '../web/navigation.js';

for (const lateResult of ['success', 'failure']) {
  test('leaving a discussion discards a late ' + lateResult, async () => {
    const navigation = createNavigation();
    const read = Promise.withResolvers();
    const updates = [];
    const opening = navigation.openDiscussion(() => read.promise, job => updates.push(job), error => updates.push(error));
    navigation.restore(new URL('http://fixture.test/?view=home'), {
      shared: false,
      conversation: key => assert.equal(key, null),
      workspace: assert.fail,
      replace: assert.fail,
    });
    if (lateResult === 'success') {
      read.resolve({ job: 'A' });
    } else {
      read.reject(new Error('Read failed'));
    }
    await opening;
    assert.deepEqual(updates, []);
  });
}

test('returning to the same discussion accepts only its latest read', async () => {
  const navigation = createNavigation();
  const updates = [];
  const first = Promise.withResolvers();
  const second = Promise.withResolvers();
  const open = read => navigation.openDiscussion(() => read.promise, job => updates.push(job), assert.fail);
  const a = open(first);
  navigation.begin();
  const b = open(second);
  const backToA = open({ promise: Promise.resolve({ job: 'latest A' }) });
  await backToA;
  first.resolve({ job: 'old A' });
  second.resolve({ job: 'old B' });
  await Promise.all([a, b]);
  assert.deepEqual(updates, ['latest A']);
});

test('the current discussion reports its failure', async () => {
  const navigation = createNavigation();
  const issue = new Error('Discussion unavailable');
  const errors = [];
  await navigation.openDiscussion(() => Promise.reject(issue), assert.fail, error => errors.push(error));
  assert.deepEqual(errors, [issue]);
});

for (const pages of [['Settings'], ['Settings', 'Home']]) {
  test('a submitted action respects navigation to ' + pages.join(' and back to '), async () => {
    const navigation = createNavigation();
    const success = Promise.withResolvers();
    const failure = Promise.withResolvers();
    const activity = [];
    const handlers = { remember: job => activity.push(job), present: assert.fail, onError: assert.fail };
    const saved = navigation.submitAction(() => success.promise, handlers);
    const rejected = navigation.submitAction(() => failure.promise, handlers);

    for (const page of pages) {
      const url = new URL(page === 'Home' ? '/' : '/?view=settings', 'http://fixture.test');
      navigation.restore(url, { workspace() {}, conversation() {} });
    }
    success.resolve({ key: 'job' });
    failure.reject(new Error('Action failed'));
    assert.deepEqual(await Promise.all([saved, rejected]), [false, false]);
    assert.deepEqual(activity, [{ key: 'job' }]);
  });
}

test('the originating visit opens a saved job and reports a submission failure', async () => {
  const navigation = createNavigation();
  const activity = [];
  const opened = [];
  const errors = [];
  const handlers = {
    remember: job => activity.push(job),
    present(job) {
      opened.push(job);
      navigation.begin();
    },
    onError: error => errors.push(error),
  };
  const job = { key: 'job' };
  const error = new Error('Action failed');
  assert.equal(await navigation.submitAction(() => Promise.resolve(job), handlers), true);
  assert.equal(await navigation.submitAction(() => Promise.reject(error), handlers), false);
  assert.deepEqual(activity, [job]);
  assert.deepEqual(opened, [job]);
  assert.deepEqual(errors, [error]);
});
