(() => {
  const key = 'rexy-appearance';
  const root = document.documentElement;
  const apply = value => {
    if (value === 'day' || value === 'night') root.dataset.appearance = value;
    else delete root.dataset.appearance;
  };

  try {
    apply(localStorage.getItem(key));
  } catch {
    // The browser can block local storage. System appearance is the default.
  }

  document.addEventListener('change', event => {
    if (!event.target.matches('input[type="radio"][data-appearance-choice]') || !event.target.checked) return;
    const value = event.target.value;
    apply(value);
    try {
      localStorage.setItem(key, value);
    } catch {
      // The selected appearance still applies to the current page.
    }
  });

  window.addEventListener('storage', event => {
    if (event.key !== key && event.key !== null) return;
    apply(event.newValue);
    for (const control of document.querySelectorAll('[data-appearance-choice]')) {
      control.checked = control.value === (root.dataset.appearance || 'system');
    }
  });
})();
