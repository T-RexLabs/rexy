import { button, modal, statusBadge } from '../ui.js';

const dialog = document.querySelector('#review-dialog');
const openSources = modal(dialog, { dismissOnBackdrop: true });
const close = dialog.querySelector('button');
const sources = button('Sources (1)', () => openSources({ focus: close }));
sources.setAttribute('aria-haspopup', 'dialog');
document.querySelector('#review-actions').append(statusBadge('Complete', 'completed'), sources);
document.querySelector('#review-statuses').append(
  statusBadge('Running', 'running'),
  statusBadge('Complete', 'completed'),
  statusBadge('Needs review', 'needs_review'),
);
