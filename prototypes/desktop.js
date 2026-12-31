'use strict';

const byId = id => document.getElementById(id);
const html = str => String(str).replace(/[&<>"']/g, c => ({
  '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
})[c]);

function icon(name, size = 18) {
  return `<svg aria-hidden="true" class="glyph" width="${size}" height="${size}" viewBox="0 0 24 24"
    fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${lucide[name]}</svg>`;
}

function tool(action, label, symbol, size = 18, pressed = null) {
  const state = pressed === null ? '' : `aria-pressed="${pressed}"`;
  return `<button class="tool" type="button" data-action="${action}" title="${html(label)}"
    aria-label="${html(label)}" ${state}>${icon(symbol, size)}</button>`;
}

const desktop = byId('desktop');
const settings = byId('settings');
const editor = byId('editor');
const tray = byId('tray');
const menu = byId('menu');
const notices = new Map();
const panels = {};
const dark = matchMedia('(prefers-color-scheme: dark)');
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
let target = 'clipboard';
let theme;

function setTheme(value) {
  theme = value;
  document.documentElement.dataset.theme = value === 'auto' ? (dark.matches ? 'dark' : 'light') : value;
}
dark.addEventListener('change', () => setTheme(theme));
setTheme('auto');

function animate(node, frames, duration = 165) {
  if (!reduced.matches) node.animate(frames, {duration, easing:'cubic-bezier(.18,.8,.25,1)'});
}

function reveal(node) {
  node.hidden = false;
  animate(node, [{opacity: .4, translate:'0 -5px'}, {opacity:1, translate:'0'}]);
}

function clearFeedback(panel) {
  for (const [owner, {notice, timer}] of notices) {
    if (panel && owner !== panel) continue;
    clearTimeout(timer);
    notice.remove();
    notices.delete(owner);
  }
}

function feedback(panel, text, undo, lastBounds) {
  clearFeedback(panel);
  const notice = document.createElement('div');
  notice.className = 'notice';
  notice.setAttribute('role','status');
  const label = document.createElement('span');
  label.textContent = text;
  notice.append(label);
  if (undo) {
    const button = document.createElement('button');
    button.innerHTML = icon('undo-2', 15) + '撤销';
    button.onclick = () => { clearFeedback(panel); undo(); };
    notice.append(button);
  }
  if (lastBounds) {
    // The launch demo closes its panel before reporting the selected item.
    const {left, bottom, width} = lastBounds;
    notice.style.left = (left + width/2)+'px';
    notice.style.setProperty('--panel-bottom',bottom+'px');
    notice.style.maxWidth = Math.min(420,width-12)+'px';
    document.body.append(notice);
  } else panel.append(notice);
  animate(notice, [{opacity:0}, {opacity:1}]);
  const timer = setTimeout(() => clearFeedback(panel), undo ? 4400 : 1700);
  notices.set(panel, {notice, timer});
}

const fit = (n, low, high) => Math.max(low, Math.min(n, high));
function alignTabs(tabs) {
  const active = tabs.querySelector('[aria-current=true], [aria-pressed=true]');
  const indicator = tabs.querySelector('.indicator');
  if (!indicator) return;
  indicator.hidden = !active;
  if (!active || !tabs.clientWidth) return;
  const center = active.offsetLeft + active.offsetWidth/2;
  indicator.style.translate = (center-indicator.offsetWidth/2)+'px 0';
  if (active.offsetLeft < tabs.scrollLeft || active.offsetLeft+active.offsetWidth > tabs.scrollLeft+tabs.clientWidth) {
    tabs.scrollLeft = center-tabs.clientWidth/2;
  }
}

function place(el, x, y) {
  el.style.left = fit(x, 8, innerWidth - el.offsetWidth - 8) + 'px';
  el.style.top = fit(y, 8, innerHeight - el.offsetHeight - 8) + 'px';
}

function dismiss() {
  menu.hidden = true;
  panels.clipboard?.clearPreview();
}

function contextMenu(event, entries) {
  dismiss();
  menu.replaceChildren();
  for (const entry of entries) {
    if (!entry) {
      menu.append(document.createElement('hr'));
      continue;
    }
    const [symbol, label, action, key = ''] = entry;
    const button = document.createElement('button');
    button.setAttribute('role', 'menuitem');
    button.innerHTML = icon(symbol, 16) + html(label) + '<kbd>' + html(key) + '</kbd>';
    button.disabled = !action;
    button.onclick = () => {
      dismiss();
      action();
    };
    menu.append(button);
  }
  reveal(menu);
  place(menu, event.clientX, event.clientY);
  menu.querySelector('button:enabled')?.focus({preventScroll:true});
}

function configure(page = 'general') {
  dismiss();
  panels.launcher.stop();
  clearFeedback();
  openSettings(page);
}
settings.addEventListener('close', () => clearFeedback(settings));

function activate(id) {
  if (target !== id) {
    panels[target]?.stop();
    target = id;
  }
  for (const node of desktop.children) node.classList.toggle('front', node.id === id);
}

function syncTray() {
  tray.replaceChildren();
  for (const [id, name, symbol] of [['clipboard','剪贴板','clipboard'], ['launcher','启动面板','layout-grid']]) {
    if (byId(id).hidden && mtPrefs[id+'Enabled']) {
      tray.insertAdjacentHTML('beforeend', tool(id, name, symbol, 19));
    }
  }
  if (tray.children.length || !desktop.querySelector('.window:not([hidden])')) {
    tray.insertAdjacentHTML('beforeend', tool('settings','设置','settings',19));
    tray.hidden = false;
  } else tray.hidden = true;
}

function showPanel(id, visible = true) {
  const panel = byId(id);
  dismiss();
  clearFeedback(panel);
  panel.hidden = !visible || !mtPrefs[id+'Enabled'];
  if (panel.hidden) {
    panels[id].stop();
    const other = desktop.querySelector('.window:not([hidden])');
    if (other) activate(other.id);
  } else {
    activate(id);
    panel.focus({preventScroll:true});
    panel.scrollIntoView({block:'nearest'});
    reveal(panel);
  }
  reposition();
  syncTray();
}

function hidePanels() {
  clearFeedback();
  if (settings.open || editor.open) return;
  for (const id in panels) {
    if (!byId(id).hidden) showPanel(id, false);
  }
}

tray.onclick = e => {
  const action = e.target.closest('button')?.dataset.action;
  if (action === 'settings') configure();
  else if (action) showPanel(action);
};

// Displacements stay relative to the centered layout, including after a resize.
function constrain(panel, x = 0, y = 0) {
  const rect = panel.getBoundingClientRect();
  const dx = Number(panel.dataset.x || 0) + fit(x, 8-rect.left, innerWidth-rect.right-8);
  const dy = Number(panel.dataset.y || 0) + fit(y, 8-rect.top, innerHeight-rect.bottom-8);
  panel.dataset.x = dx;
  panel.dataset.y = dy;
  panel.style.transform = `translate(${dx}px,${dy}px)`;
}

let movingWindow = null;
function endMove() {
  if (!movingWindow) return;
  const {handle, pointerId, moved} = movingWindow;
  movingWindow = null;
  if (handle.hasPointerCapture(pointerId)) handle.releasePointerCapture(pointerId);
  if (moved) {
    const suppress = ev => { ev.preventDefault(); ev.stopPropagation(); };
    handle.addEventListener('click', suppress, {capture:true, once:true});
    setTimeout(() => handle.removeEventListener('click', suppress, true), 0);
  }
}

desktop.addEventListener('pointerdown', e => {
  const panel = e.target.closest('.window');
  if (!panel) return hidePanels();
  endMove();
  activate(panel.id);
  if (e.button !== 0 || e.pointerType !== 'mouse' || desktop.scrollHeight > innerHeight ||
      e.target.closest('button:not(.empty),input,.clip,.search')) return;
  const handle = e.target.closest('.bar,#history,#grid,.empty');
  if (!handle) return;
  const move = movingWindow = {x:e.clientX, y:e.clientY, pointerId:e.pointerId, handle, moved:false};
  handle.setPointerCapture(e.pointerId);
  handle.onpointermove = ev => {
    if (movingWindow !== move || !handle.hasPointerCapture(e.pointerId)) return;
    const dx = ev.clientX-move.x, dy = ev.clientY-move.y;
    if (!move.moved && Math.hypot(dx,dy) < 4) return;
    if (!move.moved && panel.id === 'clipboard') panels.clipboard.clearPreview();
    move.moved = true;
    constrain(panel, dx, dy);
    move.x = ev.clientX;
    move.y = ev.clientY;
    panels.launcher.positionSearch();
  };
  handle.onlostpointercapture = () => {
    handle.onpointermove = null;
    if (movingWindow === move) endMove();
  };
});
window.addEventListener('pointerup', endMove, true);
window.addEventListener('pointercancel', endMove);

function reposition() {
  endMove();
  if (settings.open) return;
  for (const panel of desktop.children) {
    panel.dataset.x = panel.dataset.y = 0;
    panel.style.transform = '';
  }
  panels.launcher.positionSearch();
  dismiss();
}

function applyPreferences() {
  setTheme(mtPrefs.theme);
  for (const id in panels) {
    const panel = byId(id);
    panel.style.opacity = mtPrefs[id+'Opacity']/100;
    if (!mtPrefs[id+'Enabled']) showPanel(id, false);
    panels[id].refresh();
  }
  syncTray();
  reposition();
}

document.addEventListener('pointerdown', e => {
  if (settings.open || editor.open) return;
  if (!menu.contains(e.target)) menu.hidden = true;
  if (!e.target.closest('#history,#preview')) panels.clipboard.clearPreview();
  if (!e.target.closest('#app-search,#launcher,#menu')) panels.launcher.closeSearch();
});

function hotkey(e) {
  return [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Win',
    e.key === ' ' ? 'Space' : e.key.toUpperCase()].filter(Boolean).join('+').toLowerCase();
}

document.addEventListener('keydown', e => {
  if (settings.open || editor.open || e.isComposing || e.defaultPrevented) return;
  if (e.target.closest('.notice button') && (e.key === 'Enter' || e.key === ' ')) return;
  if (!menu.hidden) {
    const buttons = Array.from(menu.querySelectorAll('button:enabled'));
    const i = buttons.indexOf(document.activeElement);
    if (e.key === 'Escape') { dismiss(); byId(target).focus(); }
    else if (['ArrowUp','ArrowDown','Tab'].includes(e.key)) {
      const d = e.key === 'ArrowUp' || e.shiftKey ? -1 : 1;
      buttons[(i+d+buttons.length)%buttons.length]?.focus();
    } else return;
    e.preventDefault();
    return;
  }
  for (const id in panels) {
    if (mtPrefs[id+'Enabled'] && hotkey(e) === mtPrefs[id+'Hotkey'].toLowerCase()) {
      e.preventDefault();
      if (!e.repeat) showPanel(id, byId(id).hidden || target !== id);
      return;
    }
  }
  if (e.ctrlKey && e.key === ',') { e.preventDefault(); configure(); return; }
  if (e.altKey || e.metaKey || byId(target).hidden || document.activeElement.closest('#tray')) return;
  if (panels[target].key(e)) e.preventDefault();
});

window.addEventListener('blur', () => {
  endMove();
  dismiss();
  panels.launcher?.cancelDrag();
  hidePanels();
});
window.addEventListener('resize', reposition);
window.addEventListener('preferences', applyPreferences);

function route() {
  clearFeedback();
  const view = location.hash.slice(1);
  if (settings.open) settings.close();
  for (const id in panels) {
    byId(id).hidden = !mtPrefs[id+'Enabled'] || (Object.hasOwn(panels, view) && id !== view);
  }
  activate(Object.hasOwn(panels, view) ? view : 'clipboard');
  syncTray();
  if (view === 'settings') configure();
}

window.addEventListener('hashchange', route);
window.addEventListener('DOMContentLoaded', () => {
  route();
  applyPreferences();
});
