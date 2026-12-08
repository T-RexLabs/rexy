// Each visit owns its pending reads, including repeated visits to the same URL.
export function createNavigation() {
  let visit = 0;
  let discussionVisit;

  function begin() {
    const id = ++visit;
    return () => visit === id;
  }

  async function openDiscussion(load, open, onError) {
    const current = begin();
    discussionVisit = visit;
    let view;
    try {
      view = await load();
    } catch (error) {
      if (current()) {
        onError(error);
      }
      return;
    } finally {
      if (current()) {
        discussionVisit = undefined;
      }
    }
    if (current()) {
      open(view.job);
    }
  }

  function restore(url, { shared, replace, workspace, conversation }) {
    begin();
    const view = url.searchParams.get('view');
    const discussion = url.searchParams.get('discussion');

    if (view === 'workflows' && !shared) {
      url.searchParams.set('view', 'workspaces');
      url.searchParams.delete('workflow');
      replace(url);
      return workspace('workspaces');
    }

    if (view === 'activity') {
      return workspace(view, url.searchParams.get('entry'));
    }
    if (view === 'workflows' && shared) {
      return workspace(view, url.searchParams.get('workflow'));
    }
    if (['workspaces', 'connections', 'settings'].includes(view)) {
      return workspace(view);
    }
    if (shared && (view === 'overview' || (!view && !discussion))) {
      return workspace('overview');
    }
    return conversation(discussion);
  }

  return {
    begin, openDiscussion, restore,
    get visit() { return visit; },
    get readingDiscussion() { return discussionVisit === visit; },
  };
}
