(() => {
  'use strict';
  const panel = byId('clipboard');
  const list = byId('history');
  const filters = byId('filters');
  const search = byId('clip-search');
  const input = search.querySelector('input');
  const preview = byId('preview');
  const body = preview.querySelector('.body');
  const info = preview.querySelector('.clip-meta span');
  const percent = preview.querySelector('.percent');
  filters.insertAdjacentHTML('afterend', tool('resume','恢复记录','play',16));
  const resume = panel.querySelector('[data-action=resume]');
  const types = {
    text: ['text','文本'], image: ['image','图片'], file: ['file-text','文件'], favorite: ['star','收藏']
  };
  const samples = [
    {text:'周五 14:30 设计评审\n会议室 A302，带上新版交互稿。', minutes:24, pinned:true},
    {type:'image', photo:'sunrise', text:'多洛米蒂山日出.jpg', minutes:0, favorite:true},
    {url:true, text:'https://github.com/Hunlongyu/mt', minutes:2},
    {type:'file', text:'交互设计稿.fig', details:'8.6 MB', path:'D:\\设计\\交互设计稿.fig', minutes:8, favorite:true},
    {code:true, text:'cargo build --release --locked', minutes:12},
    {color:true, text:'#2367E8', minutes:16},
    {text:'周四前确认第二版导出格式。\n保留原始分辨率，封面和目录另存为 PDF。\n图标需要同时提供 SVG 和 PNG 两种格式。', minutes:36},
    {type:'file', text:'会议纪要.docx', details:'32 KB', path:'D:\\文档\\会议纪要.docx', minutes:48},
    {type:'image', text:'山间薄雾.jpg', photo:'mist', minutes:74},
    {url:true, text:'https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html', minutes:135},
    {type:'file', text:'图标资源.zip', details:'共 3 个文件 · 2.4 MB', path:'D:\\下载\\图标资源.zip\nD:\\下载\\配色与字体.pdf\nD:\\下载\\应用图标.svg', minutes:252},
    {sensitive:true, text:'验证码 053297', minutes:406},
    {text:'下次出行\n苏州站 → 拙政园 → 平江路 → 金鸡湖', minutes:1442, favorite:true},
    {text:`四姑娘山 · 两日行程备忘

周五出发前
把两台相机的时间校准，存储卡里的旧照片各备份一份。上次大家在同一个路口拍到的云，整理出来却相差了整整一小时。这次想把沿途的画面按时间排在一起，做成一本可以从早晨一直翻到夜里的小册子。

第一天　双桥沟
07:30　早餐后在院子里碰头，带上给阿树的那卷黑白胶片。
09:00　红杉林。先拍一张大家的合照，再分开慢慢逛。
11:30　牛棚子附近见，找个能坐下来的地方吃午餐。
14:00　沿着木栈道走一段，留一点时间给画速写的人。
17:30　回住处，挑出当天最喜欢的三张照片。

想再去看看那片小水塘。去年经过时刚好下过雨，风把倒影吹成一条一条的银线。等了快半个钟头，云散开一点，雪山终于在水里露出一个尖角。那天拍得最满意的反倒是转身离开时的一张，同行的人穿着黄色外套，刚好从两棵树中间走过。

晚饭后的分工
小满负责把录音按地点命名，阿树把手绘地图上的地名核对一遍。我来整理照片，横幅和竖幅先分开存，原片保留相机里的编号。想印出来的画面另放一个文件夹，先别裁掉边缘，等确定装订方式再一起看。

第二天　长坪沟
08:00　去街角那家面馆，记得把借来的伞还给老板。
09:30　从喇嘛寺往里走。昨天如果没拍到林子里的雾，今天就把相机留给沿途的光影。
12:00　在枯树滩附近休息，录一分钟水声。
15:00　返回镇上，去取前一天寄放的行李。

给相册留的几句话
山里的早晨很安静。第一缕阳光落在对面山坡上，近处的草叶还带着霜。我们站在桥边等水面平下来，听见身后有人把保温杯的盖子拧开。后来每次翻到这张照片，我都会先想起那一声轻响。

整理清单
□ 把两天的轨迹分别标在地图上，拐弯处补上手写的小箭头。
□ 找出去年在同一座桥上拍的照片，做一对跨页。
□ 问问大家愿意在扉页上留下哪一句话。
□ 给院子里的小狗单独留一页，名字还得再问问主人。
□ 导出一份适合手机阅读的长图，再做一份印刷用的文件。

文件夹命名
照片原片 / 四姑娘山 / 01_双桥沟 / 02_长坪沟
排版文件 / 山野周末 / 试印 / 山野周末_四姑娘山徒步手记_双页展开_保留出血与裁切标记_v03.pdf

回程
车开出去很远以后，我们才发现谁都没拍住过的那间小院。好在小满画了窗台上的一排花盆。把这张画放在封底吧，旁边写上那天临走时老板说的那句话。

“等格桑花开了，再来坐坐。”`, minutes:1},
    {type:'image', text:'四姑娘山徒步手记.jpg', photo:'itinerary', minutes:1}
  ];
  const now = Date.now();
  const newestFirst = (a,b) => b.time-a.time || a.id-b.id;
  let clips = samples.map((item, i) => ({
    type:'text', id:i+1, time:now-item.minutes*60000, ...item
  })).sort(newestFirst);
  const filterKeys = ['', ...Object.keys(types)];
  filters.innerHTML = Object.entries(types).map(([key,[,label]]) =>
    `<button type="button" data-action="${key}" aria-pressed="false">${label}</button>`
  ).join('') + '<span class="indicator" aria-hidden="true" hidden></span>';
  new ResizeObserver(() => alignTabs(filters)).observe(filters);
  let filter = '', selected = 2, visible = [], timer, held = false;
  let beforeSearch, lastWheel = 0;
  let hovered, wheelPoint, sideTimer, velocity = 0, carry = 0;
  const timestamp = new Intl.DateTimeFormat('zh-CN', {
    year:'numeric', month:'2-digit', day:'2-digit', hour:'2-digit', minute:'2-digit', second:'2-digit', hour12:false
  });

  const masked = (c, prefs = mtPrefs) => c.sensitive && prefs.maskSensitive;
  const openLabel = () => [mtPrefs.openKey, {middle:'中键',right:'右键'}[mtPrefs.openMouseButton]].filter(Boolean).join(' / ');
  const openAction = c => c.url ? '打开链接' : c.type === 'file' ? '定位文件' : '';
  const summary = (c, prefs) => masked(c, prefs) ? '••••••  敏感内容' : c.text;
  const find = id => clips.find(c => c.id === Number(id));
  const rowFor = id => list.querySelector(`[data-id="${id}"]`);
  const time = stamp => {
    const age = Math.floor((Date.now() - stamp) / 60000);
    if (age < 1) return '刚刚';
    if (age < 60) return age + ' 分钟前';
    if (age < 1440) return Math.floor(age / 60) + ' 小时前';
    return new Date(stamp).toLocaleDateString('zh-CN', {month:'short',day:'numeric'});
  };

  function content(c) {
    if (c.photo) return `<img draggable="false" class="photo" alt="${html(c.text)}" src="assets/${c.photo}.jpg">`;
    if (c.type === 'file') {
      const logo = c.text.endsWith('.fig') ? '<img width="26" height="30" alt="" src="assets/apps/figma.svg">'
        : icon(c.text.endsWith('.zip') ? 'file-archive' : 'file-text', 29);
      return `<div class="file-detail">${logo}<span><strong>${html(c.text)}</strong><small>${c.details}</small></span></div>`;
    }
    if (c.url) return `<div class="url">${icon('link',16)}<span>${html(c.text)}</span></div>`;
    if (c.color) return `<div class="color-value"><span class="swatch" style="background:${c.text}"></span>${c.text}</div>`;
    if (c.code) return `<code>${html(c.text)}</code>`;
    return `<span class="snippet">${html(summary(c))}</span>`;
  }

  function row(c, i) {
    const actions = tool('favorite', c.favorite ? '取消收藏' : '收藏', 'star', 15, !!c.favorite)
      + tool('pin', c.pinned ? '取消置顶' : '置顶', 'pin', 15, !!c.pinned)
      + tool('delete', '删除', 'trash-2', 15);
    return `<article class="clip${selected === c.id ? ' selected' : ''}" data-id="${c.id}" tabindex="-1">
      <div class="clip-body"><div class="content">${content(c)}</div><div class="clip-tools">${actions}</div></div>
      <footer><span class="number">#${i+1}</span><time title="${new Date(c.time).toLocaleString('zh-CN')}">${time(c.time)}</time>
      ${icon(c.url ? 'link' : types[c.type][0], 14)}</footer></article>`;
  }

  function stopMotion() {
    clearInterval(sideTimer);
    sideTimer = null;
    velocity = carry = 0;
  }

  function clearPreview() {
    clearTimeout(timer);
    stopMotion();
    hovered = wheelPoint = null;
    preview.hidden = true;
    held = false;
  }

  function updatePercent() {
    const range = body.scrollHeight-body.clientHeight;
    percent.textContent = range > 0 ? Math.round(100*body.scrollTop/range)+'%' : '';
  }
  body.onscroll = updatePercent;
  preview.onmousedown = e => e.preventDefault();

  function positionPreview() {
    const rect = panel.getBoundingClientRect();
    const image = body.querySelector('img');
    const natural = image?.naturalWidth ? Math.max(160, Math.round(image.naturalWidth/devicePixelRatio)) : Infinity;
    const width = Math.min(fit(rect.width-24, 200, 360), natural);
    preview.style.width = (width+24)+'px';
    preview.style.maxHeight = Math.min(rect.height, innerHeight-rect.top-8)+'px';
    preview.style.opacity = panel.style.opacity;
    const left = rect.left-preview.offsetWidth-8;
    const right = rect.right+8;
    const leftFits = left >= 8;
    const rightFits = right + preview.offsetWidth <= innerWidth-8;
    const useLeft = mtPrefs.previewSide === 'left' ? leftFits || !rightFits : !rightFits && leftFits;
    // On narrow screens the clamped preview may overlap the hovered card.
    preview.style.pointerEvents = leftFits || rightFits ? '' : 'none';
    place(preview, useLeft ? left : right, rect.top);
    updatePercent();
  }

  function showPreview(id) {
    clearTimeout(timer);
    const c = find(id);
    if (!c || !rowFor(id) || panel.hidden || settings.open || editor.open || !menu.hidden) return;
    if (!preview.hidden && preview.dataset.id === String(id)) return;
    stopMotion();
    preview.dataset.id = id;
    const parts = [types[c.type][1]];
    if (masked(c)) {
      body.textContent = '••••••••  敏感内容已遮蔽';
    } else if (c.photo) {
      const img = new Image();
      img.draggable = false;
      img.alt = c.text;
      img.onload = () => {
        if (preview.hidden || !body.contains(img)) return;
        parts.splice(1, 0, `${img.naturalWidth} × ${img.naturalHeight}`);
        info.textContent = parts.join('  ·  ');
        positionPreview();
      };
      img.onerror = () => {
        if (preview.hidden || !body.contains(img)) return;
        body.textContent = '（图片不可用）';
        positionPreview();
      };
      img.src = `assets/${c.photo}.jpg`;
      body.replaceChildren(img);
    } else {
      const text = c.path ?? c.text;
      body.textContent = text;
      parts.push(`${[...text].length} 字符`, `${text ? text.split('\n').length : 0} 行`);
    }
    parts.push(timestamp.format(c.time).replaceAll('/', '-'));
    if (!masked(c) && openAction(c) && openLabel()) parts.push(openLabel()+' '+openAction(c));
    info.textContent = parts.join('  ·  ');
    if (preview.hidden) reveal(preview);
    body.scrollTop = 0;
    positionPreview();
  }

  function refresh(move = false) {
    clearPreview();
    const before = new Map(Array.from(list.children, el => [el.dataset.id, el.getBoundingClientRect().top]));
    const oldIndex = visible.findIndex(c => c.id === selected);
    const q = input.value.trim().toLowerCase();
    let ordinary = 0;
    visible = clips.filter(c => c.favorite || c.pinned || ++ordinary <= mtPrefs.historyLimit).filter(c => {
      if (search.hidden) return !filter || (filter === 'favorite' ? c.favorite : c.type === filter);
      return (summary(c) + ' ' + (c.path || '')).toLowerCase().includes(q);
    }).sort((a,b) => Number(!!b.pinned)-Number(!!a.pinned));
    if (!visible.some(c => c.id === selected)) selected = visible[fit(oldIndex,0,visible.length-1)]?.id;
    list.innerHTML = visible.length ? visible.map(row).join('') :
      `<div class="no-items">${q ? '没有匹配的记录' : filter === 'favorite' ? '暂无收藏' : '暂无记录'}</div>`;
    if (move) {
      rowFor(selected)?.scrollIntoView({block:'nearest'});
      for (const el of list.children) {
        const delta = before.get(el.dataset.id)-el.getBoundingClientRect().top;
        if (delta) animate(el,[{translate:`0 ${delta}px`},{translate:'0'}],210);
      }
    }
    resume.hidden = !mtPrefs.clipboardPaused || !search.hidden;
  }

  function previewSettings(prefs = mtPrefs) {
    resume.hidden = !prefs.clipboardPaused || !search.hidden;
    for (const c of visible) {
      if (!c.sensitive) continue;
      const snippet = rowFor(c.id)?.querySelector('.snippet');
      if (snippet) snippet.textContent = summary(c, prefs);
    }
  }

  function select(id, scroll = false) {
    rowFor(selected)?.classList.remove('selected');
    selected = Number(id);
    const row = rowFor(id);
    row?.classList.add('selected');
    if (scroll) {
      wheelPoint = null;
      row?.scrollIntoView({block:'nearest'});
    }
    if (held || (scroll && !preview.hidden)) showPreview(selected);
  }

  function changeFilter(key) {
    filter = key;
    for (const button of filters.querySelectorAll('button')) {
      button.setAttribute('aria-pressed',String(button.dataset.action === filter));
    }
    alignTabs(filters);
    list.scrollTop = 0;
    selected = null;
    refresh();
    panel.focus({preventScroll:true});
    animate(list, [{opacity:.62, translate:'0 3px'}, {opacity:1, translate:'0'}]);
  }

  function toggleSearch(open) {
    if (open) beforeSearch = {selected, scroll: list.scrollTop};
    else selected = beforeSearch?.selected;
    input.value = '';
    search.hidden = !open;
    filters.hidden = open;
    refresh();
    list.scrollTop = open ? 0 : beforeSearch?.scroll ?? 0;
    if (open) { reveal(search); input.focus(); }
    else {
      beforeSearch = null;
      alignTabs(filters);
      if (!panel.hidden) panel.focus({preventScroll:true});
    }
  }

  function edit(id, action) {
    const c = find(id);
    if (!c) return;
    select(id);
    if (action === 'delete') {
      clips.splice(clips.indexOf(c),1);
      feedback(panel,'已删除', () => {
        clips.push(c);
        clips.sort(newestFirst);
        selected = c.id;
        refresh(true);
      });
    } else if (action === 'pin') c.pinned = !c.pinned;
    else if (action === 'favorite') c.favorite = !c.favorite;
    refresh(true);
  }

  function planCleanup() {
    // Count the entire sample history, including rows outside the current filter and display limit.
    const ordinary = () => clips.filter(c => !c.favorite && !c.pinned);
    const planned = ordinary();
    return {
      count: planned.length,
      confirm() {
        const current = ordinary();
        if (current.length !== planned.length || current.some((c, i) => c !== planned[i])) return false;
        clips = clips.filter(c => c.favorite || c.pinned);
        clearFeedback(panel);
        refresh();
        return true;
      }
    };
  }

  function confirmClip(id, plain = false) {
    if (!find(id)) return;
    select(id);
    clearPreview();
    feedback(panel,(plain ? '纯文本' : '') + (mtPrefs.pasteOnConfirm ? '回贴' : '复制') + ' · #' + (visible.findIndex(c => c.id === selected)+1));
  }

  function openClip(id) {
    const c = find(id);
    if (!c || masked(c) || !openAction(c)) return;
    select(id);
    clearPreview();
    feedback(panel,openAction(c)+' · #'+(visible.indexOf(c)+1));
  }

  function help() {
    clearPreview();
    const shortcuts = [['选择记录','↑ / ↓'], ['回贴','Enter'],['纯文本回贴','Shift + Enter'],
      ['确认前五条','1 – 5'], ['切换类型','← / →'], ['搜索','Ctrl + F'], ['收藏','F'], ['置顶','T'], ['删除','Delete']];
    if (mtPrefs.spacePreview) shortcuts.push(['按住预览','Space']);
    shortcuts.push(['滚动预览','Ctrl + 滚轮 / 鼠标侧键']);
    editor.innerHTML = '<h2>剪贴板快捷键</h2>' + shortcuts.map(([label,key]) =>
      `<div class="shortcut">${label}<kbd>${key}</kbd></div>`).join('')
      + '<footer><button type="submit" autofocus>关闭</button></footer>';
    editor.querySelector('button').onclick = () => editor.close();
    editor.showModal();
  }

  function pause() {
    mtPrefs.clipboardPaused = !mtPrefs.clipboardPaused;
    refresh();
  }
  filters.onclick = e => {
    const action = e.target.closest('button')?.dataset.action;
    if (action) changeFilter(filter === action ? '' : action);
  };
  filters.addEventListener('wheel', e => {
    if (!e.deltaY || e.ctrlKey) return;
    e.preventDefault();
    const now = performance.now();
    if (lastWheel && now-lastWheel < 115) return;
    lastWheel = now;
    activate('clipboard');
    cycleFilter(Math.sign(e.deltaY));
  }, {passive:false});
  function cycleFilter(direction) {
    const index = filterKeys.indexOf(filter);
    changeFilter(filterKeys[(index+direction+filterKeys.length)%filterKeys.length]);
  }
  resume.onclick = pause;
  search.insertAdjacentHTML('afterbegin',tool('back','退出搜索','arrow-left'));
  search.querySelector('button').onclick = () => toggleSearch(false);
  input.oninput = () => { list.scrollTop = 0; refresh(); };
  list.onclick = e => {
    const card = e.target.closest('.clip');
    if (!card) return;
    const action = e.target.closest('button')?.dataset.action;
    if (action) edit(card.dataset.id, action);
    else select(card.dataset.id);
  };
  list.ondblclick = e => {
    const card = e.target.closest('.clip');
    if (card && !e.target.closest('button')) confirmClip(card.dataset.id, e.shiftKey);
  };

  function hoverAt(target) {
    const id = target?.closest('.clip')?.dataset.id;
    if (held || !mtPrefs.hoverPreview || id === hovered) return;
    hovered = id;
    clearTimeout(timer);
    if (!id) return;
    if (!preview.hidden) showPreview(id);
    else timer = setTimeout(() => showPreview(id), 180);
  }
  list.addEventListener('pointermove', e => {
    wheelPoint = null;
    if (e.pointerType === 'mouse' && !e.buttons) hoverAt(e.target);
  });
  list.onpointerleave = () => {
    hovered = wheelPoint = null;
    if (!held) clearPreview();
  };
  list.onscroll = () => {
    if (!wheelPoint) return;
    hoverAt(document.elementFromPoint(wheelPoint.x, wheelPoint.y));
  };
  function wheel(e) {
    if (e.ctrlKey) {
      e.preventDefault();
      const scroller = preview.hidden ? list : body;
      const unit = e.deltaMode === 1 ? 21 : e.deltaMode === 2 ? scroller.clientHeight : 1;
      scroller.scrollTop += e.deltaY*unit;
      if (!preview.hidden) return;
    }
    if (list.contains(e.target)) wheelPoint = {x:e.clientX, y:e.clientY};
  }
  panel.addEventListener('wheel', wheel, {passive:false});
  preview.addEventListener('wheel', wheel, {passive:false});

  // Each side button press adds momentum. Reversing direction takes effect immediately.
  function sideScroll(direction) {
    if (reduced.matches) {
      body.scrollTop += direction*180;
      return;
    }
    if (velocity*direction < 0) stopMotion();
    velocity = fit(velocity+direction*18, -60, 60);
    if (sideTimer) return;
    sideTimer = setInterval(() => {
      carry += velocity;
      body.scrollTop += Math.trunc(carry);
      carry -= Math.trunc(carry);
      velocity *= .9;
      if (Math.abs(velocity) < .4) stopMotion();
    }, 16);
  }
  // Chromium handles Back/Forward on mouseup. Keep mouse events enabled and
  // consume the matching release even if the preview closes during the press.
  let sideButton;
  document.addEventListener('pointerdown', e => {
    if (e.button !== 3 && e.button !== 4) return;
    sideButton = preview.hidden ? null : e.button;
    if (!sideButton) return;
    e.stopPropagation();
    sideScroll(e.button === 3 ? 1 : -1);
  }, true);
  for (const event of ['mousedown','mouseup','auxclick']) {
    document.addEventListener(event, e => {
      if (e.button !== sideButton) return;
      e.preventDefault();
      e.stopPropagation();
      if (event === 'auxclick') sideButton = null;
    }, true);
  }
  list.onmousedown = e => {
    if (e.button === 1 && mtPrefs.openMouseButton === 'middle') e.preventDefault();
  };
  list.onauxclick = e => {
    const card = e.target.closest('.clip');
    if (card && e.button === 1 && mtPrefs.openMouseButton === 'middle') openClip(card.dataset.id);
  };
  panel.oncontextmenu = e => {
    if (e.target === input) return;
    e.preventDefault();
    const id = Number(e.target.closest('.clip')?.dataset.id);
    const c = find(id);
    if (!c) {
      contextMenu(e, [
        search.hidden ? ['search','搜索历史内容', () => toggleSearch(true),'Ctrl+F']
          : ['arrow-left','退出搜索', () => toggleSearch(false),'Esc'],
        [mtPrefs.clipboardPaused ? 'play' : 'pause',mtPrefs.clipboardPaused ? '恢复记录' : '暂停记录',pause],
        ['keyboard','快捷键',help,'H'], null,
        ['layout-grid','启动面板', () => showPanel('launcher'),mtPrefs.launcherHotkey],
        ['settings','设置', () => configure(),'S']
      ]);
      return;
    }
    select(id);
    if (mtPrefs.openMouseButton === 'right') return openClip(id);
    contextMenu(e, [
      ['clipboard-paste', mtPrefs.pasteOnConfirm ? '回贴' : '复制', () => confirmClip(id), 'Enter'],
      !c.photo && ['text', mtPrefs.pasteOnConfirm ? '纯文本回贴' : '复制纯文本', () => confirmClip(id,true), 'Shift+Enter'],
      ['eye','预览', () => showPreview(id), mtPrefs.spacePreview ? 'Space' : ''],
      openAction(c) && openLabel() && !masked(c) ? ['external-link',openAction(c), () => openClip(id),openLabel()] : false, null,
      ['star',c.favorite ? '取消收藏' : '收藏', () => edit(id,'favorite'),'F'],
      ['pin',c.pinned ? '取消置顶' : '置顶', () => edit(id,'pin'),'T'],
      ['trash-2','删除', () => edit(id,'delete'),'Delete']
    ].filter(entry => entry !== false));
  };

  function key(e) {
    const k = e.key.toLowerCase();
    const i = visible.findIndex(c => c.id === selected);
    if (k === 'enter' && e.target.closest('button') && e.target.matches(':focus-visible')) return false;
    if (k === 'escape') {
      if (!preview.hidden) clearPreview();
      else if (!search.hidden) toggleSearch(false);
      else showPanel('clipboard',false);
    } else if (k === 'enter') confirmClip(selected,e.shiftKey);
    else if (['arrowdown','arrowup'].includes(k)) select(visible[fit(i+(k === 'arrowdown' ? 1 : -1),0,visible.length-1)]?.id,true);
    else if (k === 'f' && e.ctrlKey) {
      if (search.hidden) toggleSearch(true);
      else { input.focus(); input.select(); }
    } else if (!search.hidden && e.target === input) return false;
    else if (k === '/') {
      if (search.hidden) toggleSearch(true);
      else input.focus();
    }
    else if (k === 'home' || k === 'end') select(visible.at(k === 'home' ? 0 : -1)?.id,true);
    else if (search.hidden && (k === 'arrowleft' || k === 'arrowright' || k === 'tab')) {
      cycleFilter(k === 'arrowleft' || e.shiftKey ? -1 : 1);
    } else if (e.ctrlKey) return false;
    else if (k === 'f') edit(selected,'favorite');
    else if (k === 't') edit(selected,'pin');
    else if (k === 'delete' || k === 'd') edit(selected,'delete');
    else if (k === ' ' && mtPrefs.spacePreview) {
      if (!e.repeat) { held = true; showPreview(selected); }
    } else if (k === 's') configure();
    else if (k === 'h') help();
    else if (k === mtPrefs.openKey.toLowerCase()) openClip(selected);
    else if (/^[1-5]$/.test(k)) confirmClip(visible[Number(k)-1]?.id);
    else return false;
    return true;
  }

  window.addEventListener('keyup', e => { if (held && e.key === ' ') clearPreview(); });
  setInterval(() => {
    for (const c of visible) {
      const stamp = rowFor(c.id)?.querySelector('time');
      if (stamp) stamp.textContent = time(c.time);
    }
  }, 60000);
  panels.clipboard = {refresh, key, clearPreview, previewSettings, planCleanup, stop() {
    clearPreview();
    if (!search.hidden && panel.hidden) toggleSearch(false);
  }};
})();
