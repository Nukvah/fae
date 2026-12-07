'use strict';
/* The windows over the app with a dark veil (search, Filters, Apply preset to…): shown at once, hidden
   after a .2 s fade of the veil (style.css .closing); showing again during the fade cancels it. */
const Popup = (() => {
  function show(el) { clearTimeout(el._popHide); el.classList.remove('closing'); el.classList.add('show'); }
  function hide(el) {
    if (!el.classList.contains('show') || el.classList.contains('closing')) return;
    el.classList.add('closing');
    el._popHide = setTimeout(() => el.classList.remove('show', 'closing'), 200);
  }
  const shown = el => el.classList.contains('show') && !el.classList.contains('closing');
  return { show, hide, shown };
})();
