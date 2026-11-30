const form = document.querySelector('form');
const key = document.querySelector('#operator-key');
const status = document.querySelector('#sign-in-status');

form.addEventListener('submit', async event => {
  event.preventDefault();
  const button = form.querySelector('button');
  button.disabled = true;
  try {
    const response = await fetch('/operator/login', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ key: key.value }),
    });
    key.value = '';
    const reply = await response.json();
    if (!response.ok) throw new Error(reply.error || 'Sign-in failed.');
    sessionStorage.setItem('rexy-operator', reply.session);
    const target = new URL(sessionStorage.getItem('rexy-sign-in-return') || '/', location.origin);
    sessionStorage.removeItem('rexy-sign-in-return');
    location.replace(target.origin === location.origin && target.pathname !== '/operator' ? target.href : '/');
  } catch (error) {
    status.textContent = error.message;
    key.focus();
  } finally {
    button.disabled = false;
  }
});
