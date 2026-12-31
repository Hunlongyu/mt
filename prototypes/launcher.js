(() => {
  'use strict';
  const panel = byId('launcher');
  const grid = byId('grid');
  const tabs = byId('categories');
  const search = byId('app-search');
  const input = search.querySelector('input');
  const results = byId('results');
  const effects = {
    particles: ['star','粒子'],
    soft: ['layout-grid','柔和底色']
  };

  search.firstElementChild.insertAdjacentHTML('afterbegin', tool('back','关闭搜索','arrow-left'));

  const groups = [
    ['常用', [
      ['chrome','Chrome'], ['visual-studio-code','VS Code'], ['telegram','Telegram'], ['notion-icon','Notion'],
      ['figma','Figma'], ['obsidian-icon','Obsidian'], ['github-icon','GitHub','https://github.com'], ['terminal','终端'],
      ['microsoft-edge','Edge'], ['codex','Codex'], ['slack-icon','Slack'], ['spotify-icon','Spotify'],
      ['google-gmail','邮件'], ['google-calendar','日历'], ['google-drive','云端硬盘'], ['google-photos','相册'],
      ['adobe-photoshop','Photoshop'], ['adobe-illustrator','Illustrator'], ['sketch','Sketch'], null,
      ['postman-icon','Postman'], ['docker-icon','Docker'], ['git-icon','Git'], ['sublimetext-icon','Sublime']
    ]],
    ['办公', [
      ['microsoft-teams','Teams'], ['zoom-icon','Zoom'], ['microsoft-onedrive','OneDrive'], ['dropbox','Dropbox'],
      ['google-gmail','Gmail'], ['google-calendar','Google 日历'], ['notion-icon','项目周报'], ['slack-icon','Slack']
    ]],
    ['开发', [
      ['visual-studio','Visual Studio'], ['cursor-icon','Cursor'], ['jetbrains-icon','JetBrains'], ['postman-icon','Postman'],
      ['python','Python'], ['nodejs-icon','Node.js'], ['rust','Rust 文档','https://doc.rust-lang.org/'], ['git-icon','Git Bash'],
      ['docker-icon','Docker Desktop'], ['terminal','PowerShell'], ['codex','Codex'], ['github-icon','MT','https://github.com/Hunlongyu/mt']
    ]],
    ['收藏', [
      ['openai-icon','ChatGPT','https://chatgpt.com/'], ['youtube-icon','YouTube','https://www.youtube.com/'],
      ['google-maps','地图','https://maps.google.com/'], ['figma','Figma 社区','https://www.figma.com/community'],
      ['firefox','Firefox'], ['discord-icon','Discord']
    ]]
  ].map(([name, items]) => ({
    name, items: items.map(item => {
      if (!item) return null;
      const [logo, title, path] = item;
      return {logo, title, path: path || `D:\\Apps\\${title}\\${title}.exe`};
    })
  }));

  // The prototype only knows these sample paths, never the machine's processes.
  const programKey = path => path.trim().replace(/^"(.+)"$/, '$1').replaceAll('/','\\').toLowerCase();
  const running = new Map([
    ...groups[0].items.slice(0,2).map(app => app.path),
    'C:\\Windows\\System32\\mspaint.exe',
    'C:\\Windows\\System32\\notepad.exe',
    'D:\\Tools\\Debug\\viewer.exe',
    'D:\\Tools\\Release\\viewer.exe'
  ].map(path => [programKey(path),path]));
  const isRunning = app => app && running.has(programKey(app.path));
  // The sample data above is laid out on a 4 × 6 grid.
  let columns = 4, rows = 6;
  const capacity = () => columns * rows;
  const tile = i => grid.querySelector(`[data-slot="${i}"]`);
  const firstFree = group => group.items.indexOf(null);
  const hasRoom = group => firstFree(group) !== -1;
  let current = groups[0], focus = 0, drag, matches = [], matchIndex = 0;
  let lastFineWheel, ignoreClick = false;
  let highlighted, keyboardActive = false, pointerX, pointerY;
  function setEffect(id = mtPrefs.launcherEffect) {
    const next = typeof id === 'string' && Object.hasOwn(effects,id) ? id : 'particles';
    mtPrefs.launcherEffect = next;
    if (grid.dataset.effect === next) return;
    grid.dataset.effect = next;
    if (next === 'particles' && highlighted && !highlighted.classList.contains('empty')) {
      scatterParticles(highlighted);
    }
  }
  setEffect();

  function addGroup(name, list = groups) {
    const group = {name, items:Array(list[0].items.length).fill(null)};
    list.push(group);
    return group;
  }
  function placeOverflow(app, removedName, list = groups) {
    let group = list.find(hasRoom);
    if (!group) {
      let name = '其他';
      let n = 2;
      while (name === removedName || list.some(g => g.name === name)) name = '其他 ' + n++;
      group = addGroup(name, list);
    }
    const slot = firstFree(group);
    group.items[slot] = app;
    return {group, slot};
  }
  function remapSlot(slot, oldCols, cols, count) {
    const row = Math.floor(slot / oldCols), col = slot % oldCols;
    return row < count && col < cols ? row * cols + col : -1;
  }
  function fitAxis(size, limit, used) {
    // Keep the earliest gaps that fit, dropping empty rows or columns from the end.
    const positions = Array(size).fill(-1);
    let gaps = Math.max(0,limit - used.size);
    for (let i = 0, next = 0; i < size && next < limit; i++) {
      if (!used.has(i)) {
        if (!gaps) continue;
        gaps--;
      }
      positions[i] = next++;
    }
    return positions;
  }
  function resizeGroups(list, cols, count) {
    const oldCols = columns, oldRows = rows;
    const limit = cols * count;
    const overflow = [];
    // Reserve surviving coordinates before using gaps for displaced items.
    for (const group of list) {
      if (oldCols === cols && oldRows === count && group.items.length === limit) continue;
      const previous = group.items, excess = [];
      // Test both axes against the same original grid, including partially filled lines.
      const usedCols = new Set(), usedRows = new Set();
      previous.forEach((app,i) => {
        if (!app) return;
        usedCols.add(i % oldCols);
        usedRows.add(Math.floor(i / oldCols));
      });
      const x = fitAxis(oldCols,cols,usedCols), y = fitAxis(oldRows,count,usedRows);
      group.items = Array(limit).fill(null);
      previous.forEach((app,i) => {
        if (!app) return;
        const col = x[i % oldCols], row = y[Math.floor(i / oldCols)];
        if (col === -1 || row === -1) excess.push(app);
        else group.items[row * cols + col] = app;
      });
      for (const app of excess) {
        const slot = firstFree(group);
        if (slot === -1) overflow.push(app);
        else group.items[slot] = app;
      }
    }
    for (const app of overflow) placeOverflow(app, null, list);
  }

  function image(item, inGrid = false) {
    const mark = item.logo || (/^https?:/i.test(item.path) ? 'link' : /\.exe$/i.test(item.path) ? 'app-window' : 'file-text');
    const dark = ['github-icon','openai-icon','rust','codex'].includes(mark);
    const src = item.logo && mark !== 'terminal' ? `assets/apps/${mark}.svg` : '';
    const graphic = src ? `<img alt="" draggable="false" ${dark ? 'data-mono' : ''} src="${src}">` : icon(mark);
    let glow = '';
    if (inGrid) {
      // A CSS copy can use the SVG's colors even on file://, where canvas readback is blocked.
      glow = src && !dark ? `<span class="icon-glow rim" style="background-image:url('${src}')"></span>`
        : `<span class="icon-glow${item.logo ? '' : ' generic'}"></span>`;
    }
    return `<span class="app-icon" data-mark="${mark}" aria-hidden="true">${graphic}${glow}</span>`;
  }
  function choose(index, keyboard = false) {
    tile(focus)?.setAttribute('tabindex','-1');
    focus = index;
    const el = tile(index);
    if (el) {
      el.tabIndex = 0;
      if (keyboard) {
        el.focus({preventScroll:true});
        highlight(el,true);
      }
    }
  }

  const switchDuration = {push:220, axis:190, cover:220, fade:180};
  let switching;
  function stopSwitch() {
    if (!switching) return;
    const {node, previous, frame} = switching;
    cancelAnimationFrame(frame);
    previous.remove();
    node.style.translate = node.style.opacity = node.style.background = '';
    switching = null;
  }
  reduced.addEventListener('change', stopSwitch);

  function switchStyle(prefs) {
    tabs.dataset.animation = prefs.launcherAnimation;
    tabs.style.setProperty('--indicator-duration', (205 / prefs.launcherSpeed) + 'ms');
  }

  function animateSwitch(node, prefs, direction = 1) {
    stopSwitch();
    const mode = prefs.launcherAnimation;
    if (!direction || !switchDuration[mode] || reduced.matches || drag?.app) return;
    const duration = switchDuration[mode] / prefs.launcherSpeed;
    const width = node.clientWidth;
    if (!width) return;

    // Keep the existing tiles visible until their replacements have slid into place.
    const previous = node.cloneNode(node !== grid);
    previous.removeAttribute('id');
    previous.classList.add('outgoing');
    previous.inert = true;
    node.before(previous);
    if (node === grid) previous.append(...node.children);
    if (mode === 'cover') node.style.background = 'var(--surface)';
    switching = {node, previous};
    const start = performance.now();
    const smooth = t => t * t * (3 - 2 * t);
    function move(now) {
      const t = Math.max(0, (now - start) / duration);
      if (t >= 1) return stopSwitch();
      if (mode === 'push' || mode === 'cover') {
        const x = Math.round(direction * width * (1 - t) ** 2.45);
        node.style.translate = x + 'px';
        if (mode === 'push') previous.style.translate = (x - direction * width) + 'px';
      } else {
        const axis = mode === 'axis';
        const u = Math.min(1, t / (axis ? .53 : .42));
        const v = Math.max(0, axis ? (t - .34) / .66 : (t - .42) / .58);
        previous.style.opacity = 1 - smooth(u);
        node.style.opacity = smooth(v);
        if (axis) {
          previous.style.translate = Math.round(-direction * 48 * (1 - (1 - u) ** 1.5)) + 'px';
          node.style.translate = Math.round(direction * 48 * (1 - v) ** 2) + 'px';
        }
      }
      switching.frame = requestAnimationFrame(move);
    }
    move(start);
  }

  function renderGrid(direction = 0, items = current.items, prefs = mtPrefs) {
    const restoreFocus = keyboardActive && search.hidden;
    highlight();
    focus = fit(focus,0,capacity()-1);
    animateSwitch(grid, prefs, direction);
    grid.innerHTML = items.map((app,index) => {
      const name = app?.title || '空槽 ' + (index+1);
      const source = drag?.app && drag.app === app ? ' source' : '';
      return `<button class="tile${app ? source : ' empty'}${isRunning(app) ? ' running' : ''}" data-slot="${index}"
        ${app ? '' : 'title="添加启动项"'} aria-label="${html(name)}" tabindex="${index === focus ? 0 : -1}">
        ${app ? image(app,true)+'<span class="app-name">'+html(name)+'</span>' : icon('plus',17)}</button>`;
    }).join('');
    if (restoreFocus && !direction) choose(focus,true);
  }

  function renderTabs(list = groups) {
    const selected = groups.indexOf(current);
    tabs.innerHTML = list.map((group,i) =>
      `<button data-group="${i}" aria-current="${selected === i}">${html(group.name)}</button>`
    ).join('')+'<span class="indicator" aria-hidden="true"></span>';
    alignTabs(tabs);
  }
  function scatterParticles(button) {
    const random = (min,max) => min + Math.random() * (max - min);
    const colors = [];
    function layer(burst) {
      const dots = [], lights = [];
      const rows = burst ? 5 : 4;
      // Give each side its own vertical bands so the dots stay around the icon.
      for (const side of [-1,1]) {
        for (let i = 0; i < rows; i++) {
          if (!colors.length) colors.push('cyan','violet','pink','mint','gold','accent');
          const [color] = colors.splice(Math.floor(Math.random() * colors.length),1);
          const ink = 'var(--'+color+')';
          const x = Math.round(50 + side * (burst ? random(32,46) : random(34,43)));
          const y = Math.round((i + random(.27,.73)) * 100 / rows);
          const at = `${x}% ${y}%`;
          const size = burst ? random(1,1.7) : random(1.3,2.3);
          dots.push(`radial-gradient(circle at ${at}, ${ink} ${size.toFixed(1)}px, transparent ${(size+.6).toFixed(1)}px)`);
          if (burst && (i === 0 || i === rows-1)) {
            const angle = Math.atan2((y-50)*1.1,(x-50)*1.64);
            lights.push(`linear-gradient(${angle}rad, transparent 40%, ${ink} 50%, transparent 60%) ${at} / 11px 8px no-repeat`);
          } else if (!burst && size > 1.8) {
            lights.push(`radial-gradient(circle at ${at}, color-mix(in srgb, ${ink} 40%, transparent), transparent 8px)`);
          }
        }
      }
      return dots.concat(lights).join(',');
    }
    button.style.setProperty('--particles',layer(false));
    button.style.setProperty('--burst',layer(true));
    button.style.setProperty('--scatter-time',Math.round(random(520,690))+'ms');
    button.style.setProperty('--burst-delay',Math.round(random(50,140))+'ms');
  }

  function highlight(button, keyboard = false) {
    keyboardActive = keyboard;
    if (button === highlighted) return;
    highlighted?.classList.remove('highlight');
    highlighted = button;
    if (!button) return;
    button.classList.add('highlight');
    if (grid.dataset.effect === 'particles' && !button.classList.contains('empty')) scatterParticles(button);
  }
  grid.addEventListener('focusin', e => {
    if (e.target.matches('.tile:focus-visible')) highlight(e.target,true);
  });
  grid.addEventListener('focusout', () => { if (keyboardActive) highlight(); });
  grid.addEventListener('pointerleave', () => { if (!keyboardActive) highlight(); });
  // A grid rebuild can send pointerover without the user moving the mouse.
  panel.addEventListener('pointerover', e => {
    if (!keyboardActive && !drag && !e.buttons) highlight(e.target.closest('.tile'));
    const button = e.target.closest('.tile:not(.empty),#categories button');
    if (!button || button.contains(e.relatedTarget)) return;
    const label = button.querySelector('.app-name') || button;
    // Font descenders can add a pixel to scrollHeight even when both lines fit.
    const extraLine = label.scrollHeight - label.clientHeight > parseFloat(getComputedStyle(label).lineHeight) / 2;
    if (!drag && (extraLine || label.scrollWidth > label.clientWidth)) {
      button.title = label.textContent;
    } else {
      button.removeAttribute('title');
    }
  });
  function selectTab(index) {
    for (const button of tabs.querySelectorAll('button')) button.setAttribute('aria-current',String(+button.dataset.group === index));
    alignTabs(tabs);
  }
  function switchTo(group, direction = Math.sign(groups.indexOf(group)-groups.indexOf(current))) {
    if (group === current) return;
    current = group;
    focus = 0;
    selectTab(groups.indexOf(group));
    renderGrid(direction);
  }
  function cycle(d) {
    switchTo(groups[(groups.indexOf(current)+d+groups.length)%groups.length],d);
  }
  function applyGrid() {
    // The viewport only scales the existing cells. Only applied settings move items.
    const {launcherColumns:cols, launcherRows:count} = mtPrefs;
    if (editor.open || (grid.childElementCount && cols === columns && count === rows)) return;
    cancelDrag();
    const focused = current.items[focus];
    const selected = focused || current.items.find(Boolean);
    const nextFocus = remapSlot(focus,columns,cols,count);

    resizeGroups(groups, cols, count);
    columns = cols;
    rows = count;
    const slot = current.items.indexOf(selected);
    focus = nextFocus === -1 || (focused && slot !== -1) ? Math.max(0,slot) : nextFocus;
    drawLayout(groups, cols, count);
    if (!search.hidden) findMatches();
  }
  function drawLayout(list, cols, count) {
    panel.style.setProperty('--columns',cols);
    panel.style.setProperty('--rows',count);
    renderGrid(0, list[groups.indexOf(current)].items);
    renderTabs(list);
  }
  let previewGroups = groups;
  function previewSettings(prefs = mtPrefs, key) {
    const {launcherColumns:cols, launcherRows:count} = prefs;
    if (cols !== +panel.style.getPropertyValue('--columns') || count !== +panel.style.getPropertyValue('--rows')) {
      // Each draft starts from the committed coordinates, including empty rows and overflow.
      previewGroups = prefs === mtPrefs ? groups : groups.map(group => ({...group, items:group.items.slice()}));
      if (previewGroups !== groups) resizeGroups(previewGroups, cols, count);
      drawLayout(previewGroups, cols, count);
    }
    switchStyle(prefs);
    grid.dataset.effect = prefs.launcherEffect;
    const selected = +tabs.querySelector('[aria-current=true]').dataset.group;
    if (key === 'launcherAnimation' || key === 'launcherSpeed') {
      const next = (selected + 1) % previewGroups.length;
      selectTab(next);
      renderGrid(1, previewGroups[next].items, prefs);
    }
    if (key === 'launcherEffect') {
      highlight();
      highlight(grid.querySelector('.tile:not(.empty)'));
    }
    if (prefs === mtPrefs) {
      previewGroups = groups;
      if (selected !== groups.indexOf(current)) {
        renderTabs();
        renderGrid();
      }
      stopSwitch();
      highlight();
    }
  }
  function refresh() {
    switchStyle(mtPrefs);
    if (mtPrefs.launcherAnimation === 'none') stopSwitch();
    setEffect();
    applyGrid();
    positionSearch();
  }

  function closeSearch() {
    search.hidden = true;
    input.value = '';
    results.replaceChildren();
  }
  function positionSearch() {
    if (search.hidden) return;
    const rect = panel.getBoundingClientRect();
    search.style.width = Math.min(404,Math.max(rect.width,300))+'px';
    const bar = search.offsetHeight-results.offsetHeight;
    // Pick a side using room for the empty state (about two rows), independent
    // of the current match count. Only the list grows or scrolls as we type.
    const minimum = bar+83;
    const above = rect.top >= minimum+16;
    let x = rect.left;
    let y = Math.max(8,Math.min(rect.top,innerHeight-minimum-8));
    if (!above) {
      if (rect.right+search.offsetWidth+16 <= innerWidth) {
        x = rect.right+8;
      } else if (rect.bottom+minimum+16 <= innerHeight) y = rect.bottom+8;
      else if (rect.left >= search.offsetWidth+16) {
        x = rect.left-search.offsetWidth-8;
      } else y = Math.min(y,Math.max(8,rect.top-bar-8));
    }
    search.classList.toggle('above',above);
    const available = (above ? rect.top-16 : innerHeight-y-8)-bar;
    results.style.setProperty('--results-space',Math.max(0,Math.floor(available))+'px');
    if (above) y = rect.top-search.getBoundingClientRect().height-8;
    place(search,x,y);
  }
  function highlightMatch(next, follow = true) {
    matchIndex = fit(next,0,matches.length-1);
    for (const [i,row] of Array.from(results.children).entries()) {
      const selected = matches.length > 0 && i === matchIndex;
      row.classList.toggle('current',selected);
      if (selected) row.scrollIntoView({block:'nearest'});
    }
    if (follow && matches.length) useResult(matchIndex,'preview');
    else if (follow) highlight();
  }
  function matchRank(app, group, query) {
    const title = app.title.toLowerCase();
    if (title === query) return 0;
    if (title.startsWith(query)) return 1;
    if (title.includes(query)) return 2;
    if (group.name.toLowerCase().includes(query) || app.path.toLowerCase().includes(query)) return 3;
    // Match short forms such as pm for Postman without searching across path components.
    let at = -1;
    return [...query].every(ch => (at = title.indexOf(ch,at+1)) >= 0) ? 4 : -1;
  }
  function findMatches() {
    const q = input.value.trim().toLowerCase();
    matches = [];
    if (q) for (const group of groups) {
      for (const app of group.items) {
        if (!app) continue;
        const rank = matchRank(app,group,q);
        if (rank >= 0) matches.push({app,group,rank});
      }
    }
    matches.sort((a,b) => a.rank-b.rank);
    results.innerHTML = matches.map(({app,group},i) =>
      `<div data-result="${i}">
        <button class="result-main" title="${html(app.path)}">${image(app)}<span class="result-label">${html(app.title)}</span><small>${html(group.name)}</small></button>
        ${tool('locate','定位到网格 (Ctrl+Enter)','layout-grid',16)}
      </div>`
    ).join('');
    if (q && !matches.length) results.innerHTML = '<div class="no-items">没有匹配的启动项</div>';
    positionSearch();
    highlightMatch(0);
  }
  function openSearch(value = '') {
    cancelDrag();
    input.value = value;
    reveal(search);
    input.focus({preventScroll:true});
    findMatches();
  }
  function launch(item, again = false) {
    if (!item) return;
    const bounds = panel.getBoundingClientRect();
    showPanel('launcher',false);
    feedback(panel,again ? '再打开一次 · '+item.title : item.title,null,bounds);
  }
  function useResult(index, action) {
    const match = matches[index];
    if (!match || !groups.includes(match.group)) return;
    const {app, group} = match;
    const slot = group.items.indexOf(app);
    if (slot < 0) return;
    if (action === 'launch') return launch(app);
    const preview = action === 'preview';
    if (!preview) closeSearch();
    stopSwitch();
    switchTo(group,0);
    choose(slot,!preview);
    if (preview) highlight(tile(slot),true);
    if (action === 'edit') editApp(slot);
  }
  input.oninput = findMatches;
  search.querySelector('button').onclick = () => { closeSearch(); choose(focus,true); };
  results.onclick = e => {
    const button = e.target.closest('button');
    if (button) useResult(button.closest('[data-result]').dataset.result,button.dataset.action || 'launch');
  };
  results.onpointermove = e => {
    const row = e.target.closest('[data-result]');
    if (row) highlightMatch(+row.dataset.result,false);
  };

  function form(title, fields, accept, submit, cancel = '取消') {
    cancelDrag();
    closeSearch();
    editor.innerHTML = `<form><h2>${html(title)}</h2>${fields}
      <footer><button type="button">${cancel}</button><button type="submit">${accept}</button></footer></form>`;
    editor.querySelector('footer button').onclick = () => editor.close();
    editor.querySelector('form').onsubmit = e => {
      e.preventDefault();
      if (submit(new FormData(e.target)) !== false) editor.close();
    };
    editor.showModal();
    editor.querySelector('input,select,button[type=submit]')?.focus();
  }
  function field(name,label,value = '') {
    return `<label>${label}<input name="${name}" value="${html(value)}" required pattern=".*\\S.*" maxlength="256"></label>`;
  }
  function runningPicker(expanded) {
    const paths = new Map(running);
    for (const group of groups) {
      for (const item of group.items) if (item) paths.delete(programKey(item.path));
    }
    const list = Array.from(paths.values(),path => {
      const name = path.split('\\').pop();
      return `<button type="button" data-path="${html(path)}" title="${html(path)}">
        <span>${html(name)}</span><small>${html(path)}</small></button>`;
    });
    return `<details class="running-picker"${expanded ? ' open' : ''}>
      <summary>${icon('app-window',16)}从运行中的程序添加${icon('chevron-down',16)}</summary>
      ${list.length ? '<input type="search" aria-label="搜索程序名或路径" placeholder="搜索程序名或路径" autocomplete="off">' : ''}
      <div>${list.join('')}<p${list.length ? ' hidden' : ''}>${list.length ? '未找到匹配的程序' : '没有可添加的运行程序'}</p></div>
    </details>`;
  }
  function bindRunningPicker() {
    const picker = editor.querySelector('.running-picker');
    const fields = editor.querySelector('form').elements;
    const name = fields.namedItem('name'), path = fields.namedItem('path');
    const filter = picker.querySelector('input');
    const summary = picker.querySelector('summary');
    const rows = [...picker.querySelectorAll('button')];
    let suggestion = '';
    function collapse() {
      picker.open = false;
      summary.focus();
    }
    if (filter) filter.oninput = () => {
      const text = programKey(filter.value);
      for (const row of rows) row.hidden = !programKey(row.dataset.path).includes(text);
      picker.querySelector('p').hidden = rows.some(row => !row.hidden);
    };
    picker.ontoggle = () => {
      if (picker.open) (filter || summary).focus();
    };
    picker.onclick = e => {
      const program = e.target.closest('button');
      if (!program) return;
      path.value = program.dataset.path;
      path.setCustomValidity('');
      if (!name.value.trim() || name.value === suggestion) {
        suggestion = program.querySelector('span').textContent.replace(/\.exe$/i,'');
        name.value = suggestion;
      }
      filter.value = '';
      filter.oninput();
      collapse();
    };
    picker.onkeydown = e => {
      if (!picker.open || e.isComposing) return;
      const visible = rows.filter(row => !row.hidden);
      if (e.key === 'Escape') collapse();
      else if (e.key === 'Enter' && e.target === filter) visible[0]?.click();
      else if (visible.length && ['ArrowDown','ArrowUp'].includes(e.key)) {
        const i = visible.indexOf(e.target);
        const next = e.key === 'ArrowDown' ? i+1 : (i < 0 ? 0 : i)-1;
        visible[(next+visible.length)%visible.length].focus();
      } else return;
      e.preventDefault();
    };
    if (picker.open) (filter || summary).focus();
  }
  function editApp(i = firstFree(current), fromRunning = false) {
    const app = current.items[i];
    form(app ? '编辑启动项' : '添加启动项',
      field('name','名称',app?.title) + field('path','路径或网址',app?.path) +
      (app ? '' : runningPicker(fromRunning)), '保存', data => {
        const item = {logo:app?.logo, title:data.get('name').trim(), path:data.get('path').trim()};
        if (isRunning(item) && groups.some(g => g.items.some(other =>
          other && other !== app && programKey(other.path) === programKey(item.path)))) {
          const path = editor.querySelector('[name=path]');
          path.setCustomValidity('此程序已在启动面板中');
          path.reportValidity();
          path.oninput = () => path.setCustomValidity('');
          return false;
        }
        if (i === -1) {
          const {group, slot} = placeOverflow(item);
          current = group;
          focus = slot;
          renderTabs();
          feedback(panel,'已添加到「'+group.name+'」');
        } else {
          current.items[i] = item;
          focus = i;
        }
        renderGrid();
        queueMicrotask(() => choose(focus,true));
      });
    if (!app) bindRunningPicker();
  }
  function remove(i) {
    const app = current.items[i];
    if (!app) return;
    form('删除启动项',`移除「${html(app.title)}」？<p>原文件会保留。</p>`,'是',() => {
      current.items[i] = null;
      renderGrid();
    },'否');
  }
  function editGroup(group) {
    form(group ? '重命名分类' : '新增分类',field('name','名称',group?.name),'保存',data => {
      const name = data.get('name').trim();
      if (groups.some(g => g !== group && g.name === name)) {
        const input = editor.querySelector('input');
        input.setCustomValidity('已有同名分类');
        input.reportValidity();
        input.oninput = () => input.setCustomValidity('');
        return false;
      }
      if (group) group.name = name;
      else {
        current = addGroup(name);
        focus = 0;
        renderGrid();
      }
      renderTabs();
    });
  }
  function deleteGroup(group) {
    if (groups.length === 1) return;
    const items = group.items.filter(Boolean);
    const warning = items.length ? `<p>${items.length} 个启动项将移到其他分类。</p>` : '';
    form('删除分类',`删除「${html(group.name)}」？${warning}`,'删除',() => {
      groups.splice(groups.indexOf(group),1);
      const moved = items.map(app => placeOverflow(app,group.name));
      if (current === group) {
        current = moved[0]?.group ?? groups[0];
        focus = moved[0]?.slot ?? 0;
      }
      renderTabs();
      renderGrid();
    });
  }
  function transfer(source, i, dest, j) {
    const app = source.items[i];
    if (!app || (source === dest && i === j)) return;
    if (j === -1) return feedback(panel,'「'+dest.name+'」已满');
    const other = dest.items[j], oldCols = columns;
    source.items[i] = other;
    dest.items[j] = app;
    renderGrid();
    if (dest === current) choose(j);
    feedback(panel,other ? '已交换位置' : source === dest ? '已移动' : '已移至「'+dest.name+'」', () => {
      // A resize may have removed either endpoint or filled it with another item.
      const a = remapSlot(i,oldCols,columns,rows);
      const b = remapSlot(j,oldCols,columns,rows);
      if (a === -1 || b === -1 || !groups.includes(source) || !groups.includes(dest) ||
          source.items[a] !== other || dest.items[b] !== app) {
        feedback(panel,'启动项已更改，无法撤销');
        return;
      }
      source.items[a] = app;
      dest.items[b] = other;
      switchTo(source);
      focus = a;
      renderGrid();
      choose(focus,true);
    });
  }
  function moveTo(i) {
    const options = groups.map((g,k) => g === current || !hasRoom(g) ? '' : `<option value="${k}">${html(g.name)}</option>`);
    form('移动到分类',`<select name="group" aria-label="分类">${options.join('')}</select>`,'移动',data => {
      const dest = groups[data.get('group')];
      transfer(current,i,dest,firstFree(dest));
    });
  }
  panel.oncontextmenu = e => {
    e.preventDefault();
    const button = e.target.closest('button');
    const group = groups[button?.dataset.group];
    if (group) return contextMenu(e,[
      ['plus','新增分类', () => editGroup()],
      ['pencil','重命名分类', () => editGroup(group)],
      ['trash-2','删除分类',groups.length>1 ? () => deleteGroup(group) : null]
    ]);

    const i = button?.hasAttribute('data-slot') ? Number(button.dataset.slot) : undefined;
    if (i !== undefined) choose(i);
    const app = current.items[i];
    if (app) return contextMenu(e, [
      ['external-link','打开', () => launch(app),'Enter'],
      ...(isRunning(app) ? [['app-window','再打开一次', () => launch(app,true)]] : []),
      ['pencil','编辑', () => editApp(i),'F2'],
      ['folder','移动到分类', groups.some(g => g !== current && hasRoom(g)) ? () => moveTo(i) : null],
      null,['trash-2','删除', () => remove(i),'Delete']
    ]);

    setEffect();
    const chooseEffect = () => contextMenu(e, [
      ...Object.entries(effects).map(([id,[symbol,name]]) => [
        grid.dataset.effect === id ? 'check' : symbol, name, () => setEffect(id)
      ]),
      null,['arrow-left','返回',showMenu]
    ]);
    const showMenu = () => contextMenu(e, [
      ['plus','添加启动项', () => editApp(i),'Insert'],
      ['app-window','从运行中的程序添加', () => editApp(i,true)],
      ['search','搜索所有分类', () => openSearch(),'Ctrl+F'],
      ['folder','新增分类', () => editGroup()],
      ['mouse-pointer-2','悬浮效果',chooseEffect,effects[grid.dataset.effect][1]],
      null,['clipboard','剪贴板', () => showPanel('clipboard'),mtPrefs.clipboardHotkey],
      ['settings','设置', () => configure(),'Ctrl+,']
    ]);
    showMenu();
  };
  grid.onclick = e => {
    const button = e.target.closest('button');
    if (!button || (ignoreClick && e.detail)) return;
    const i = Number(button.dataset.slot);
    if (current.items[i]) launch(current.items[i]);
    else editApp(i);
  };
  tabs.onclick = e => {
    const b = e.target.closest('button');
    if (b && (!ignoreClick || !e.detail)) switchTo(groups[b.dataset.group]);
  };

  // Keep the source item and its group stable while the grid below the pointer changes.
  function press(e) {
    if (keyboardActive) highlight(e.target.closest('.tile'));
    if (e.button !== 0 || e.pointerType !== 'mouse') return;
    lastFineWheel = null;
    ignoreClick = false;
    const b = e.target.closest('button');
    if (!b) return;
    const i = Number(b.dataset.slot);
    const tab = groups[b.dataset.group];
    if (!tab) choose(i);
    if (!tab && !current.items[i]) return;
    drag = {x:e.clientX, y:e.clientY, id:e.pointerId, group:tab || current, i, app:tab ? null : current.items[i]};
  }
  grid.onpointerdown = tabs.onpointerdown = press;
  function hit(x,y) {
    panel.querySelector('.over')?.classList.remove('over');
    const button = document.elementFromPoint(x,y)?.closest('.tile,#categories button');
    if (button && (drag.app || button.hasAttribute('data-group'))) {
      button.classList.add('over');
      return button;
    }
  }
  function moveGhost(e) {
    if (!drag.ghost) {
      stopSwitch();
      highlight();
      ignoreClick = true;
      panel.setPointerCapture(drag.id);
      drag.ghost = document.createElement('div');
      drag.ghost.className = 'drag-image';
      drag.ghost.innerHTML = drag.app ? image(drag.app) : html(drag.group.name);
      document.body.append(drag.ghost);
      if (drag.app) tile(drag.i)?.classList.add('source');
    }
    drag.ghost.style.left = e.clientX+'px';
    drag.ghost.style.top = e.clientY+'px';
  }
  window.addEventListener('pointermove', e => {
    const moved = e.clientX !== pointerX || e.clientY !== pointerY;
    pointerX = e.clientX;
    pointerY = e.clientY;
    if (keyboardActive && moved && !e.buttons && panel.contains(e.target)) highlight(e.target.closest('.tile'));
    if (!drag || e.pointerId !== drag.id) return;
    if (!drag.ghost && Math.hypot(e.clientX-drag.x,e.clientY-drag.y)<6) return;
    moveGhost(e);
    hit(e.clientX,e.clientY);
  });
  function cancelDrag() {
    lastFineWheel = null;
    if (!drag) return;
    const {id,ghost} = drag;
    drag = null;
    ghost?.remove();
    if (panel.hasPointerCapture(id)) panel.releasePointerCapture(id);
    panel.querySelectorAll('.over,.source').forEach(b => b.classList.remove('over','source'));
  }
  panel.addEventListener('lostpointercapture', cancelDrag);
  window.addEventListener('pointercancel', cancelDrag);
  window.addEventListener('pointerup', e => {
    if (!drag || e.pointerId !== drag.id) return;
    const {app,i,group,ghost} = drag;
    const target = ghost && hit(e.clientX,e.clientY);
    cancelDrag();
    if (!target) return;
    const dest = groups[target.dataset.group];
    if (app) {
      if (!dest) transfer(group,i,current,Number(target.dataset.slot));
      else if (dest !== group) transfer(group,i,dest,firstFree(dest));
    } else if (dest && dest !== group) {
      const j = groups.indexOf(dest);
      groups.splice(groups.indexOf(group),1);
      groups.splice(j,0,group);
      renderTabs();
    }
  });
  panel.addEventListener('wheel', e => {
    if (e.defaultPrevented || e.shiftKey || e.ctrlKey || e.altKey || e.metaKey ||
        Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
    const heldApp = drag?.app;
    if (!menu.hidden || editor.open || settings.open || (!heldApp && (drag || movingWindow || e.buttons))) {
      e.preventDefault();
      return;
    }
    const direction = Math.sign(e.deltaY);
    e.preventDefault();
    // Only throttle small pixel deltas in the same direction, never wheel notches.
    const fine = e.deltaMode === WheelEvent.DOM_DELTA_PIXEL && Math.abs(e.deltaY) < 40;
    if (fine && lastFineWheel?.direction === direction && e.timeStamp - lastFineWheel.time < 115) return;
    lastFineWheel = fine ? {direction,time:e.timeStamp} : null;
    if (keyboardActive) highlight(e.target.closest('.tile'));
    // A wheel turn can start the drag before the pointer moves. Capture before rebuilding the grid.
    if (heldApp) moveGhost(e);
    cycle(direction);
    if (heldApp) hit(e.clientX,e.clientY);
  }, {passive:false});

  function key(e) {
    const k = e.key;
    if (drag) {
      if (k === 'Escape') cancelDrag();
      return true;
    }
    if (k === 'Enter' && !e.ctrlKey && e.target.closest('button') && e.target.matches(':focus-visible')) return false;
    if (k === 'Process' && search.hidden) { openSearch(); return false; }
    if (!search.hidden) {
      if (k === 'Escape') {
        if (input.value) { input.value = ''; findMatches(); }
        else { closeSearch(); choose(focus,true); }
      } else if (k === 'ArrowDown' || k === 'ArrowUp') highlightMatch(matchIndex+(k === 'ArrowDown' ? 1 : -1));
      else if (k === 'Enter' || k === 'F2') {
        const index = e.target.closest('[data-result]')?.dataset.result ?? matchIndex;
        useResult(index,k === 'F2' ? 'edit' : e.ctrlKey ? 'locate' : 'launch');
      }
      else return false;
    } else if (k === 'Escape') showPanel('launcher',false);
    else if (k === 'Tab') { cycle(e.shiftKey ? -1 : 1); choose(focus,true); }
    else if (k === 'Insert') editApp(current.items[focus] ? firstFree(current) : focus);
    else if (k === 'F2' && current.items[focus]) editApp(focus);
    else if (k === 'Delete') remove(focus);
    else if (k === 'Enter') launch(current.items[focus]);
    else if (e.ctrlKey && k.toLowerCase() === 'f') openSearch();
    else if (k === 'Home' || k === 'End' || k.startsWith('Arrow')) {
      const end = capacity()-1;
      const delta = {ArrowLeft:-1,ArrowRight:1,ArrowUp:-columns,ArrowDown:columns};
      choose(k === 'Home' ? 0 : k === 'End' ? end : fit(focus+delta[k],0,end),true);
    } else if (!e.ctrlKey && k.length === 1 && k.trim()) openSearch(k);
    else return false;
    return true;
  }
  function stop() {
    stopSwitch();
    highlight();
    closeSearch();
    cancelDrag();
  }
  editor.addEventListener('close', applyGrid);
  new ResizeObserver(() => alignTabs(tabs)).observe(tabs);
  panels.launcher = {key,refresh,closeSearch,positionSearch,cancelDrag,stop,effects,animateSwitch,previewSettings};
})();
