// Each visit owns its pending reads, including repeated visits to the same URL.
export function createNavigation() {
  let visit = 0;

  function begin() {
    const id = ++visit;
    return () => visit === id;
  }

  async function openDiscussion(load, open, onError) {
    const current = begin();
    let view;
    try {
      view = await load();
    } catch (error) {
      if (current()) {
        onError(error);
      }
      return;
    }
    if (current()) {
      open(view.job);
    }
  }

  return { begin, openDiscussion, get visit() { return visit; } };
}
