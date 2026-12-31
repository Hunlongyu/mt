(() => {
  'use strict';
  const dialog = document.querySelector('#settings');
  const pages = {
    general: ['常规', 'settings'],
    launcher: ['启动面板', 'layout-grid', '唤起与布局', '边缘唤起', '程序规则'],
    clipboard: ['剪贴板', 'clipboard', '常规', '预览与打开', '历史数据'],
    gestures: ['鼠标手势', 'mouse-pointer-2', '手势规则', '触发与反馈', '生效范围'],
    lock: ['锁屏', 'monitor-off', '常规', '文字与样式'],
    about: ['关于 MT', 'info']
  };
  const directions = {
    1: 'down-left', 2: 'down', 3: 'down-right', 4: 'left',
    6: 'right', 7: 'up-left', 8: 'up', 9: 'up-right'
  };
  const actions = ['最小化', '滚动到底部', '删除', '后退', '前进', '取消', '滚动到顶部',
    '最大化或还原', '关闭窗口', '刷新', '打开程序所在文件夹', '关闭标签页',
    '新建标签页', '复制', '粘贴', '增大音量', '减小音量', '静音', '播放或暂停'];
  const lockDefaults = {lockBlack: false, lockText: '', lockStyle: 'normal', lockSize: 16, lockColor: 'white'};
  const lockColors = {white:'白色', blue:'蓝色', mint:'薄荷绿', gold:'金色', pink:'粉色'};
  const saved = window.mtPrefs = {
    theme: 'auto', autoStart: false, adminSupport: false, autoCheckUpdates: true,
    launcherEnabled: true, launcherHotkey: 'Alt+Space', launcherColumns: 4, launcherRows: 6,
    launcherOpacity: 95, launcherEffect: 'particles', launcherAnimation: 'push', launcherSpeed: '0.5',
    launcherEdgeEnabled: false, launcherEdgeZones: ['left'],
    launcherEdgeMode: 'outer', launcherEdgeSuppressFullscreen: true,
    launcherEdgeBlocklist: [], launcherEdgeAllowlist: [],
    clipboardEnabled: true, clipboardHotkey: 'Alt+C', clipboardOpacity: 95, clipboardPaused: false,
    clipboardSuppressFullscreen: true, clipboardPlacement: 'cursor', pasteOnConfirm: true,
    hoverPreview: true, spacePreview: true, previewSide: 'left', openKey: 'O', openMouseButton: 'middle',
    historyLimit: 500, storageLimit: 1000, maskSensitive: true,
    gesturesEnabled: false, gestureTrigger: 'right', gestureTrail: true, gestureShowName: true,
    gestureThreshold: 20, gestureTimeout: 1000, disableGesturesFullscreen: true,
    excludedProcesses: [], gestureAllowlist: [],
    rules: [
      ...['1', '2', '3', '4', '6', '7', '8', '9', '26', '39', '86'].map((path, i) =>
        ({path, action: actions[i], process: ''})),
      ...['chrome.exe', 'msedge.exe'].map(process => ({path: '26', action: '关闭标签页', process}))
    ],
    lockEnabled: false, lockPaused: false, lockHotkey: 'Alt+L', requirePassword: false, hasPassword: false,
    ...lockDefaults
  };

  let draft, page, tabs, recording;
  let pendingPassword = null;
  const invalidNumbers = new Map();
  const find = selector => dialog.querySelector(selector);
  const escape = text => text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('"', '&quot;');
  const mark = value => value ? 'checked' : '';
  const section = (title, ...rows) => `<section>${title ? `<h3>${title}</h3>` : ''}${rows.join('')}</section>`;
  const row = (name, control) => `<div class="pref-row"><span>${name}</span>${control}</div>`;
  const toggle = (key, label) => `<input type="checkbox" role="switch" data-key="${key}"
    aria-label="${label}" ${mark(draft[key])}>`;
  const flag = (key, label) => row(label, toggle(key, label));
  const picker = html => `<div class="pref-picker">${html}${icon('chevron-down', 16)}</div>`;
  const select = (key, label, items) => row(label, picker(`<select data-key="${key}" aria-label="${label}">
    ${Object.entries(items).map(([value, title]) =>
      `<option value="${value}" ${String(draft[key]) === value ? 'selected' : ''}>${title}</option>`).join('')}</select>`));
  const numberInput = (key, label, min, max) => `<input aria-label="${label}" type="number" min="${min}" max="${max}"
    required data-key="${key}" value="${invalidNumbers.get(key)?.value ?? draft[key]}">`;
  const number = (key, label, min, max, unit = '') => row(label,
    `<label class="pref-unit">${numberInput(key,label,min,max)}${unit}</label>`);
  const keys = shortcut => shortcut.split('+').map(key => `<kbd>${key}</kbd>`).join('');
  const shortcut = (key, label) => row(label, `<button class="pref-hotkey" data-hotkey="${key}"
    aria-label="${label}" title="点击后按下快捷键">${keys(draft[key])}</button>`);
  const progress = (value, min, max) => `${(value - min) * 100 / (max - min)}%`;
  const slider = (key, label, min, max) => `<input aria-label="${label}" type="range" min="${min}" max="${max}"
    style="--fill:${progress(draft[key], min, max)}" data-key="${key}" value="${draft[key]}">`;
  const opacity = (key, label, min) => row(label, `<div class="pref-range">
    ${slider(key,label + '不透明度',min,100)}<output>${draft[key]}%</output></div>`);
  const processList = (block, allow) => section('程序规则',
    `<div class="pref-lists">${[[block,'禁用程序'], [allow,'仅允许这些程序']].map(([key, name]) =>
      `<label>${name}<textarea spellcheck="false" placeholder="每行一个程序名，如 game.exe"
        data-key="${key}">${escape(draft[key].join('\n'))}</textarea></label>`).join('')}</div>`);

  function general() {
    const themes = [['auto', '跟随系统'], ['light', '浅色'], ['dark', '深色']];
    return section('主题', `<div class="pref-themes">${themes.map(([id, name]) =>
      `<label><input type="radio" name="theme" value="${id}" data-key="theme" ${mark(id === draft.theme)}>
        <span class="pref-scene" aria-hidden="true">
          <i class="pref-window"><i></i><i></i><i></i></i>
          <b>${icon('check', 13)}</b>
        </span>${name}</label>`).join('')}</div>`)
      + section('启动与运行', flag('autoStart', '开机启动'),
        flag('adminSupport', '管理员窗口支持'))
      + section('面板不透明度', opacity('launcherOpacity', '启动面板', 30),
        opacity('clipboardOpacity', '剪贴板', 60));
  }

  function launcher(tab) {
    if (tab === 2) return processList('launcherEdgeBlocklist', 'launcherEdgeAllowlist');
    if (tab === 1) {
      const zones = {topLeft:'左上角', top:'上边缘', topRight:'右上角', left:'左边缘', center:'',
        right:'右边缘', bottomLeft:'左下角', bottom:'下边缘', bottomRight:'右下角'};
      return section('', flag('launcherEdgeEnabled', '启用边缘唤起'),
        `<div class="pref-edges">${Object.entries(zones).map(([id, label]) => label
          ? `<button data-zone="${id}" aria-pressed="${draft.launcherEdgeZones.includes(id)}">${label}</button>`
          : `<span>${icon('monitor', 24)}</span>`).join('')}</div>`,
        select('launcherEdgeMode', '多显示器', {outer:'仅桌面最外缘', every:'每个显示器边缘'}),
        flag('launcherEdgeSuppressFullscreen', '全屏时暂停唤起'));
    }
    const {effects} = panels.launcher;
    if (typeof draft.launcherEffect !== 'string' || !Object.hasOwn(effects,draft.launcherEffect)) {
      draft.launcherEffect = 'particles';
    }
    return section('', shortcut('launcherHotkey', '唤起快捷键'))
      + section('分类布局', number('launcherColumns', '列数', 3, 20), number('launcherRows', '行数', 3, 20),
        select('launcherAnimation', '分类切换动画', {
          push:'整页推移', axis:'共享轴滑移', cover:'覆盖滑入', fade:'淡出淡入', indicator:'仅指示线', none:'无动画'
        }),
        select('launcherSpeed', '动画速度', {'0.5':'0.5×', '0.75':'0.75×', '1.0':'1×'}),
        '<div class="pref-grid"><div class="grid-viewport"><div id="pref-grid"></div></div><output></output></div>')
      + section('图标悬浮效果', `<div class="pref-effects" role="radiogroup" aria-label="图标悬浮效果">
        ${Object.entries(effects).map(([id,[,name]]) => `<label>
          <input type="radio" name="launcherEffect" data-key="launcherEffect" value="${id}" ${mark(id === draft.launcherEffect)}>
          <span>${name}</span></label>`).join('')}
      </div>`);
  }

  function clipboard(tab) {
    if (tab === 2) return section('容量与隐私', number('historyLimit', '显示条数', 1, 100000),
      number('storageLimit', '存储上限', 1, 100000), flag('maskSensitive', '遮蔽敏感内容'))
      + section('历史清理', row('保留收藏、置顶和本机备份',
        '<button class="pref-btn" data-cleanup>清理普通记录</button>'));
    if (tab === 1) {
      const letters = 'ABCEGIJKLMNOPQRUVWXYZ'.split('').map(c => [c, c]);
      return section('内容预览', flag('hoverPreview', '悬停预览'), flag('spacePreview', '空格预览'),
        select('previewSide', '预览位置', {left:'面板左侧', right:'面板右侧'}))
        + section('链接与文件', select('openKey', '打开按键', {'':'禁用', ...Object.fromEntries(letters)}),
          select('openMouseButton', '鼠标打开方式', {middle:'鼠标中键', right:'鼠标右键', none:'禁用'}));
    }
    return section('', shortcut('clipboardHotkey', '唤起快捷键'), flag('clipboardPaused', '暂停记录'),
      flag('pasteOnConfirm', '确认后自动粘贴'), flag('clipboardSuppressFullscreen', '全屏时暂停唤起'),
      select('clipboardPlacement', '面板位置', {cursor:'鼠标附近', center:'屏幕居中'}));
  }

  function requestCleanup(button) {
    const plan = panels.clipboard.planCleanup();
    const controls = button.closest('.pref-row');
    const previous = [...controls.children];
    const message = plan.count ? `删除 ${plan.count} 条普通记录，无法撤销。` : '暂无普通记录可清理';
    controls.innerHTML = `<span role="status">${message}<small>保留收藏、置顶和本机备份。</small></span>
      <button class="pref-btn" data-confirm-cleanup ${plan.count ? '' : 'disabled'}>确认清理</button>
      <button class="pref-btn" data-cancel-cleanup>取消</button>`;
    const reset = () => {
      controls.replaceChildren(...previous);
      button.focus({preventScroll:true});
    };
    const cancel = find('[data-cancel-cleanup]');
    cancel.onclick = reset;
    cancel.focus();
    find('[data-confirm-cleanup]').onclick = () => {
      reset();
      const success = plan.confirm();
      previewPanel();
      feedback(dialog, success ? `已清理 ${plan.count} 条普通记录` : '历史记录已变化，请重新确认清理范围');
    };
  }

  const arrows = path => [...path].map(n => icon('arrow-' + directions[n], 17)).join('');
  function gestures(tab) {
    if (tab === 2) return section('', flag('disableGesturesFullscreen', '全屏程序中禁用'))
      + processList('excludedProcesses', 'gestureAllowlist');
    if (tab === 1) return section('触发方式',
      select('gestureTrigger', '触发键', {right:'右键', middle:'中键', x1:'侧键 M4', x2:'侧键 M5'}),
      number('gestureThreshold', '方向分段阈值', 5, 200, '像素'),
      number('gestureTimeout', '停顿取消', 0, 10000, '毫秒'))
      + section('视觉反馈', flag('gestureTrail', '显示轨迹'), flag('gestureShowName', '显示动作名称'));
    return `<div class="pref-rule-head"><span>${draft.rules.length} 条规则</span>
      <button class="pref-btn" data-rule="-1">${icon('plus', 15)}添加手势</button></div>
      <div class="pref-rules">${draft.rules.map(({path, action, process}, i) =>
        `<div class="pref-rule">
          <span>${arrows(path)}</span><span>${action}</span><span>${escape(process || '全局')}</span>
          <button data-rule="${i}" aria-label="编辑手势 ${action}">${icon('pencil', 15)}</button>
          <button data-remove="${i}" aria-label="删除手势 ${action}">${icon('trash-2', 15)}</button>
        </div>`).join('')}</div>`;
  }

  function passwordHint() {
    if (pendingPassword === true) return '已输入新密码';
    return saved.hasPassword && pendingPassword === null ? '留空保留原密码' : '1–128 位字母或数字';
  }

  function lock(tab) {
    if (tab === 1) return `<div class="pref-lock-heading"><h3>锁屏预览</h3>
      <label class="pref-enable">全黑模式${toggle('lockBlack', '全黑模式')}</label>
      <button data-reset-lock>${icon('undo-2',14)}恢复默认</button></div>
      <div class="pref-lock-preview" data-theme="dark" role="group" aria-label="锁屏预览">
        <div class="pref-lock-title"></div><div class="pref-lock-hint"></div>
      </div>` + section('',
      row('显示文字', `<div class="pref-lock-input"><input type="text" data-key="lockText" aria-label="显示文字"
        autocomplete="off" placeholder="留空时显示解锁提示" value="${escape(draft.lockText)}"><span></span></div>`),
      row('文字样式', `<div class="pref-effects pref-lock-styles" role="radiogroup" aria-label="文字样式">
        ${Object.entries({normal:'常规', bold:'粗体', italic:'斜体', boldItalic:'粗斜体'}).map(([style, label]) =>
          `<label><input type="radio" name="lockStyle" data-key="lockStyle" value="${style}" ${mark(style === draft.lockStyle)}>
            <span>${label}</span></label>`).join('')}
      </div>`),
      row('字号', `<div class="pref-range pref-lock-size">${slider('lockSize','字号滑块',12,72)}
        <label>${numberInput('lockSize','字号',12,72)} px</label></div>`),
      row('文字颜色', `<div class="pref-lock-colors" data-theme="dark" role="radiogroup" aria-label="文字颜色">
        ${Object.entries(lockColors).map(([color, label]) => `<label title="${label}">
          <input type="radio" name="lockColor" data-key="lockColor" aria-label="${label}" value="${color}" ${mark(color === draft.lockColor)}>
          <span data-color="${color}">${icon('check', 15)}</span></label>`).join('')}
      </div>`));
    return section('', shortcut('lockHotkey', '锁屏快捷键'), flag('lockPaused', '暂停锁屏'))
      + section('', select('requirePassword', '解锁方式', {false:'回车或锁屏快捷键', true:'密码解锁'}),
        `<div class="pref-row" id="pref-password" ${draft.requirePassword ? '' : 'hidden'}>解锁密码
          <input type="password" maxlength="128" autocomplete="new-password" id="pref-secret"
            aria-label="解锁密码" placeholder="${passwordHint()}"></div>`)
      + `<p class="pref-warning">${icon('info', 15)}锁屏仅遮挡屏幕，不会锁定 Windows 账户。</p>`;
  }

  function readLockText(input, composing) {
    // HTML maxlength counts UTF-16 units. Match the native limit in Unicode code points.
    const text = input.value.replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g, '');
    draft.lockText = [...text.slice(0,160)].slice(0,80).join('');
    if (!composing && draft.lockText !== input.value) input.value = draft.lockText;
  }

  function updateLockPreview() {
    const title = find('.pref-lock-title'), hint = find('.pref-lock-hint');
    find('.pref-lock-preview + section').hidden = draft.lockBlack;
    const label = draft.lockText.trim();
    const unlock = draft.requirePassword ? '输入密码后按回车解锁' : `按回车或 ${draft.lockHotkey} 解锁`;
    title.textContent = draft.lockBlack ? '' : label || unlock;
    title.dataset.style = draft.lockStyle;
    title.dataset.color = draft.lockColor;
    title.style.fontSize = draft.lockSize + 'px';
    title.style.webkitLineClamp = draft.lockSize <= 22 ? 4 : draft.lockSize <= 29 ? 3 : draft.lockSize <= 42 ? 2 : 1;
    hint.hidden = draft.lockBlack || !label;
    hint.textContent = hint.hidden ? '' : unlock;
    find('.pref-lock-input span').textContent = [...draft.lockText].length + '/80';
    find('[data-reset-lock]').disabled = !invalidNumbers.has('lockSize')
      && Object.entries(lockDefaults).every(([key, value]) => draft[key] === value);
  }

  // The prototype simulates one release entirely in memory, including source failures.
  const release = '0.2.0';
  const sources = [
    {name: 'GitHub', available: false},
    {name: '镜像 1', available: false},
    {name: '镜像 2', available: true}
  ];
  let version = '0.2.0-dev.0', updateStage = 'idle', updateTimer, source = 0, percent = 0;
  let beforeCheck = 'idle';

  function about() {
    return `<div class="pref-about">
        <img src="../resources/logo.png" alt=""><div><strong>MT</strong><div class="pref-version"></div></div>
        <button class="pref-btn" data-update="check">检查更新</button>
      </div>
      <div class="pref-update">
        <div><strong role="status"></strong><small></small></div>
        <button class="pref-btn" data-update="install" hidden></button>
        <progress aria-label="下载进度" max="100" hidden></progress>
      </div>`
      + section('', `<label class="pref-row pref-auto-check">
          <span>自动检查更新<small>启动时检查，此后每 24 小时检查一次</small></span>
          ${toggle('autoCheckUpdates', '自动检查更新')}</label>`,
        row('开源许可', '<span>MIT</span>'));
  }

  function showUpdate() {
    if (page !== 'about' || !find('.pref-update')) return;
    const [status, detail, action] = {
      idle: ['已取消检查'],
      checking: ['正在检查更新…', '正在获取 GitHub 正式版信息'],
      current: ['已是最新版本'],
      available: [`发现新版本 ${release}`, '', '下载并校验'],
      connecting: ['正在连接下载源…', source
        ? `${sources[source-1].name} 不可用，正在切换到${sources[source].name}` : sources[0].name, '取消下载'],
      failed: ['未能连接下载源', '请稍后重试', '重新下载'],
      downloading: [`正在下载 ${release}`, `${sources[source].name} · ${percent}%`, '取消下载'],
      verifying: ['正在校验更新…', '正在核对文件大小和 SHA-256', '取消校验'],
      ready: [`${release} 已通过校验`, '重启 MT 后完成更新', '重启更新']
    }[updateStage];
    find('.pref-version').textContent = '版本 ' + version;
    const check = find('[data-update="check"]'), install = find('[data-update="install"]');
    check.textContent = updateStage === 'checking' ? '取消检查' : '检查更新';
    check.disabled = ['connecting','downloading','verifying','ready'].includes(updateStage);
    find('.pref-update strong').textContent = status;
    find('.pref-update small').textContent = detail || '优先从 GitHub 下载，连接失败时自动尝试两个镜像';
    install.hidden = !action;
    install.textContent = action || '';
    install.classList.toggle('pref-primary', ['ready','available'].includes(updateStage));
    const bar = find('.pref-update progress');
    bar.hidden = updateStage !== 'downloading';
    bar.value = percent;
  }

  function changeUpdate(stage, next, delay) {
    clearTimeout(updateTimer);
    updateStage = stage;
    showUpdate();
    if (next) updateTimer = setTimeout(next, delay);
  }

  function checkUpdates() {
    if (!['idle','current','available','failed'].includes(updateStage)) return;
    beforeCheck = updateStage;
    changeUpdate('checking', () => changeUpdate(version === release ? 'current' : 'available'), 950);
  }

  function connectSource(index) {
    if (index >= sources.length) return changeUpdate('failed');
    source = index;
    changeUpdate('connecting', () => {
      if (sources[source].available) downloadUpdate();
      else connectSource(source + 1);
    }, 850);
  }

  function downloadUpdate() {
    if (percent < 100) {
      changeUpdate('downloading', () => { percent += 10; downloadUpdate(); }, 240);
    } else {
      changeUpdate('verifying', () => changeUpdate('ready'), 1050);
    }
  }

  function confirmRestart() {
    if (!find('[data-apply]').disabled) return setError('请先应用设置，再重启更新');
    const editor = find('.pref-editor');
    editor.setAttribute('aria-label', '重启更新');
    editor.innerHTML = `<h3>重启 MT 并更新到 ${release}？</h3>
      <p>本次仅演示更新，不会重启程序或更改本机文件。</p>
      <footer><button class="pref-btn" autofocus>取消</button>
      <button class="pref-btn pref-primary" data-confirm>确认重启</button></footer>`;
    editor.onclick = event => {
      const button = event.target.closest('button');
      if (!button) return;
      editor.close();
      if (button.hasAttribute('data-confirm')) {
        version = release;
        changeUpdate('current');
        feedback(dialog, '已模拟完成更新');
      }
    };
    editor.showModal();
  }

  function automaticCheck() {
    if (saved.autoCheckUpdates) checkUpdates();
  }
  automaticCheck();
  setInterval(automaticCheck, 24 * 60 * 60 * 1000);

  const renderers = {general, launcher, clipboard, gestures, lock, about};
  function updateGrid() {
    const grid = find('#pref-grid');
    if (!grid) return;
    find('[data-key=launcherSpeed]').disabled = draft.launcherAnimation === 'none';
    const cols = draft.launcherColumns, rows = draft.launcherRows;
    grid.style.gridTemplateColumns = `repeat(${cols}, minmax(0, 1fr))`;
    grid.style.setProperty('--size', `${Math.min(16, 114 / rows - 3, 190 / cols - 3)}px`);
    grid.innerHTML = '<i></i>'.repeat(cols * rows);
    grid.parentElement.nextElementSibling.textContent = `${cols * rows} 个槽位`;
  }

  let docked, focusOwner;
  function undock() {
    if (!docked) return;
    panels[docked.id].previewSettings();
    docked.style.opacity = saved[docked.id + 'Opacity'] / 100;
    docked.style.left = docked.style.top = '';
    docked.removeAttribute('data-docked');
    docked = null;
    dialog.removeAttribute('data-docked');
    dialog.style.translate = '';
  }

  function previewPanel(key) {
    if (!dialog.open) return;
    if (docked?.id !== page) undock();
    if (!Object.hasOwn(panels, page)) return;
    docked = byId(page);
    docked.setAttribute('data-docked', '');
    docked.style.opacity = draft[page + 'Opacity'] / 100;
    panels[page].previewSettings(draft, key);
    const margin = 8, gap = 8, width = docked.offsetWidth;
    // Keep the number controls under the pointer while the new width still fits.
    if (key && dialog.hasAttribute('data-docked')) {
      const current = dialog.getBoundingClientRect();
      if (current.right + gap + width <= innerWidth - margin) {
        place(docked, current.right + gap, current.top);
        return;
      }
    }
    dialog.style.translate = '';
    const rect = dialog.getBoundingClientRect();
    let x = rect.right + gap;
    if (x + width > innerWidth - margin) {
      x = rect.left - gap - width;
      if (x < margin && rect.width + gap + width + 2 * margin <= innerWidth) {
        // Neither side of the centered dialog fits. Center the pair instead.
        const left = (innerWidth - rect.width - gap - width) / 2;
        dialog.style.translate = (left - rect.left) + 'px';
        x = left + rect.width + gap;
      }
    }
    if (x >= margin) {
      dialog.setAttribute('data-docked','');
      place(docked, x, rect.top);
    } else {
      undock();
      if (key === 'launcherAnimation' || key === 'launcherSpeed') panels.launcher.animateSwitch(find('#pref-grid'), draft);
    }
  }
  new ResizeObserver(() => previewPanel()).observe(dialog);
  window.addEventListener('resize', () => previewPanel());

  function closeSettings() {
    dialog.close();
    // A resized grid or refreshed history may have replaced the original focused node.
    if (focusOwner && !focusOwner.hidden && !focusOwner.contains(document.activeElement)) {
      (focusOwner.querySelector('[tabindex="0"], .clip.selected') || focusOwner).focus({preventScroll:true});
    }
  }

  function navigate(id, tab = tabs[id] || 0) {
    endRecording();
    const [name, , ...sections] = pages[id];
    page = id;
    tabs[id] = tab;
    dialog.querySelectorAll('[data-page]').forEach(button =>
      button.setAttribute('aria-current', button.dataset.page === id ? 'page' : 'false'));
    const switchKey = id + 'Enabled';
    find('.pref-heading').innerHTML = `<h2>${name}</h2>
      ${switchKey in draft ? `<label class="pref-enable"><span>启用${name}</span>${toggle(switchKey, '启用' + name)}</label>` : ''}`;
    const bar = find('.pref-tabs');
    bar.hidden = !sections.length;
    bar.setAttribute('aria-label', name);
    bar.innerHTML = sections.map((title, i) =>
      `<button role="tab" id="pref-tab-${i}" data-tab="${i}" aria-selected="${i === tab}"
        aria-controls="pref-content" tabindex="${i === tab ? 0 : -1}">${title}</button>`).join('');
    const body = find('.pref-body');
    if (sections.length) {
      body.setAttribute('role', 'tabpanel');
      body.setAttribute('aria-labelledby', `pref-tab-${tab}`);
    } else {
      body.removeAttribute('role');
      body.removeAttribute('aria-labelledby');
    }
    body.innerHTML = renderers[id](tab);
    body.scrollTop = 0;
    updateGrid();
    previewPanel();
    if (page === 'about') showUpdate();
    if (page === 'lock' && tab === 1) updateLockPreview();
    updateApply();
    setError('');
    animate(body, [{opacity: .7, translate:'0 3px'}, {opacity: 1, translate:'0'}], 150);
  }

  function setError(text) {
    find('.pref-error').textContent = text;
  }

  function updateApply() {
    find('[data-apply]').disabled = !invalidNumbers.size
      && !(draft.requirePassword && pendingPassword !== null)
      && JSON.stringify(draft) === JSON.stringify(saved);
  }

  function save(keepOpen) {
    if (find('.pref-editor').open || (keepOpen && find('[data-apply]').disabled)) return;
    endRecording();
    if (invalidNumbers.size) {
      const [key, field] = invalidNumbers.entries().next().value;
      if (field.page !== page || tabs[page] !== field.tab) navigate(field.page, field.tab);
      const input = find(`input[type=number][data-key="${key}"]`);
      input.focus();
      return setError(key === 'gestureTimeout' ? '停顿取消须为 0 或 200–10000 毫秒'
        : `${input.getAttribute('aria-label')}须为 ${input.min}–${input.max} 的整数`);
    }
    const shortcuts = new Map();
    for (const id of ['launcher', 'clipboard', 'lock']) {
      if (!draft[id + 'Enabled']) continue;
      const key = draft[id + 'Hotkey'];
      if (shortcuts.has(key)) {
        navigate(id, 0);
        return setError(`${key} 已用于${shortcuts.get(key)}`);
      }
      shortcuts.set(key, pages[id][0]);
    }
    if (draft.launcherEdgeEnabled && !draft.launcherEdgeZones.length) {
      navigate('launcher', 1);
      return setError('请选择至少一个屏幕边缘或角落');
    }
    if (draft.storageLimit < draft.historyLimit) {
      navigate('clipboard', 2);
      return setError('存储上限不能小于显示条数');
    }
    if (draft.requirePassword && !(pendingPassword ?? saved.hasPassword)) {
      if (page !== 'lock' || tabs.lock !== 0) navigate('lock', 0);
      find('#pref-secret').focus();
      return setError('密码须为 1–128 位英文字母或数字');
    }
    for (const key of ['excludedProcesses', 'gestureAllowlist','launcherEdgeAllowlist','launcherEdgeBlocklist']) {
      if (draft[key].length > 64 || draft[key].some(invalidProcess)) {
        navigate(key.startsWith('launcher') ? 'launcher' : 'gestures', 2);
        return setError('最多 64 个程序名，不能含路径或通配符');
      }
    }
    draft.hasPassword = draft.requirePassword;
    pendingPassword = null;
    undock();
    // Editing list and gesture drafts after Apply must not mutate the new baseline.
    Object.assign(saved, structuredClone(draft));
    window.dispatchEvent(new Event('preferences'));
    if (keepOpen) {
      find('[data-cancel-cleanup]')?.click();
      const secret = find('#pref-secret');
      if (secret) {
        secret.value = '';
        secret.placeholder = passwordHint();
      }
      setError('');
      updateApply();
      previewPanel();
      if (!dialog.contains(document.activeElement)) find('[data-save]').focus({preventScroll:true});
      feedback(dialog, '设置已应用');
    } else closeSettings();
  }

  function cancel() {
    undock();
    window.setTheme(saved.theme);
    closeSettings();
  }

  function endRecording() {
    if (!recording) return;
    recording.innerHTML = keys(draft[recording.dataset.hotkey]);
    recording = null;
  }

  function editRule(index) {
    const old = draft.rules[index];
    let path = old?.path ?? '';
    const editor = find('.pref-editor');
    editor.setAttribute('aria-label', '手势规则');
    editor.innerHTML = `<h3>${old ? '编辑' : '添加'}手势</h3><output>${arrows(path)}</output>
      <div class="pref-pad">${[7,8,9,4,5,6,1,2,3].map(n =>
        `<button data-digit="${n}" aria-label="${n === 5 ? '清空' : '方向 ' + n}">${n === 5 ? '清空' : arrows(String(n))}</button>`).join('')}</div>
      <label>适用程序<input maxlength="260" placeholder="全局" value="${escape(old?.process || '')}"></label>
      <label>执行动作${picker(`<select>${actions.map(a => `<option ${a === old?.action ? 'selected' : ''}>${a}</option>`).join('')}</select>`)}</label>
      <div role="alert"></div><footer><button class="pref-btn" data-cancel>取消</button>
        <button class="pref-btn pref-primary" data-confirm>确定</button></footer>`;
    editor.onclick = event => {
      const button = event.target.closest('button');
      if (!button) return;
      const digit = button.dataset.digit;
      const error = editor.querySelector('[role="alert"]');
      error.textContent = '';
      if (digit) {
        path = digit === '5' ? '' : (path + digit).slice(0, 15);
        editor.querySelector('output').innerHTML = arrows(path);
      } else if (button.hasAttribute('data-cancel')) editor.close();
      else {
        const process = editor.querySelector('input').value.trim().toLowerCase();
        if (!path) return error.textContent = '请选择手势方向';
        if (invalidProcess(process)) return error.textContent = '请填写程序文件名';
        if (draft.rules.some(rule => rule !== old && rule.path === path && rule.process === process))
          return error.textContent = '该程序已有相同方向的手势';
        const rule = {path, action: editor.querySelector('select').value, process};
        if (old) draft.rules[index] = rule;
        else draft.rules.unshift(rule);
        editor.close();
        navigate('gestures', 0);
      }
    };
    editor.showModal();
  }

  const invalidProcess = text => text.length > 260 || /[\\/:*?"<>|]/.test(text);
  dialog.addEventListener('click', event => {
    const button = event.target.closest('button');
    if (!button || button.closest('.pref-editor')) return;
    const data = button.dataset;
    if ('cleanup' in data) requestCleanup(button);
    if (data.update === 'check') {
      if (updateStage === 'checking') changeUpdate(beforeCheck);
      else checkUpdates();
    }
    if (data.update === 'install') {
      if (updateStage === 'ready') confirmRestart();
      else if (['available','failed'].includes(updateStage)) {
        percent = 0;
        connectSource(0);
      } else changeUpdate('available');
    }
    if (data.page) navigate(data.page);
    if (data.tab && Number(data.tab) !== tabs[page]) {
      navigate(page, Number(data.tab));
      find(`[data-tab="${data.tab}"]`).focus();
    }
    if (data.hotkey) {
      setError('');
      recording = button;
      button.textContent = '按下快捷键';
    }
    if ('resetLock' in data) {
      const scrollTop = find('.pref-body').scrollTop;
      invalidNumbers.delete('lockSize');
      Object.assign(draft, lockDefaults);
      navigate('lock', 1);
      find('.pref-body').scrollTop = scrollTop;
      find('[data-key="lockText"]').focus({preventScroll:true});
    }
    if (data.zone) {
      const zones = draft.launcherEdgeZones;
      const i = zones.indexOf(data.zone);
      if (i < 0) zones.push(data.zone);
      else zones.splice(i, 1);
      button.setAttribute('aria-pressed', i < 0);
      updateApply();
      setError('');
    }
    if (data.rule) editRule(Number(data.rule));
    if (data.remove) {
      draft.rules.splice(Number(data.remove), 1);
      navigate('gestures');
    }
    if ('apply' in data || 'save' in data) save('apply' in data);
    if ('cancel' in data) cancel();
  });

  dialog.addEventListener('input', ({target, isComposing}) => {
    const key = target.dataset.key;
    setError('');
    if (target.id === 'pref-secret') {
      // Only the validation result survives a page switch.
      pendingPassword = target.value ? /^[a-z0-9]{1,128}$/i.test(target.value) : null;
      updateApply();
    }
    if (!key) return;
    if (target.type === 'number') {
      const value = target.valueAsNumber;
      if (!target.validity.valid || (key === 'gestureTimeout' && value !== 0 && value < 200)) {
        invalidNumbers.set(key, {page, tab: tabs[page], value: target.value});
      } else {
        invalidNumbers.delete(key);
        draft[key] = value;
        if (key === 'lockSize') {
          const range = find('.pref-lock-size input[type=range]');
          range.value = value;
          range.style.setProperty('--fill', progress(value, range.min, range.max));
        } else updateGrid();
      }
    } else if (target.type === 'range') {
      draft[key] = target.valueAsNumber;
      target.style.setProperty('--fill', progress(target.valueAsNumber, target.min, target.max));
      if (key === 'lockSize') {
        invalidNumbers.delete(key);
        find('.pref-lock-size input[type=number]').value = target.value;
      } else target.nextElementSibling.textContent = target.value + '%';
    } else if (target.type === 'checkbox') {
      draft[key] = target.checked;
      if (key === 'lockBlack' && target.checked && invalidNumbers.delete('lockSize'))
        find('.pref-lock-size input[type=number]').value = draft.lockSize;
    } else if (key === 'lockText') readLockText(target, isComposing);
    else if (key === 'requirePassword') {
      draft[key] = target.value === 'true';
      find('#pref-password').hidden = !draft[key];
    } else if (target.type === 'textarea') {
      draft[key] = target.value.split('\n').map(name => name.trim()).filter(Boolean);
    } else draft[key] = target.value;
    if (key === 'theme') window.setTheme(target.value);
    if (key === 'launcherAnimation') find('[data-key=launcherSpeed]').disabled = draft[key] === 'none';
    if (['launcherColumns','launcherRows','launcherAnimation','launcherSpeed','launcherEffect','clipboardPaused','maskSensitive'].includes(key)) {
      previewPanel(key);
    }
    if (Object.hasOwn(lockDefaults,key)) updateLockPreview();
    updateApply();
  });
  dialog.addEventListener('compositionend', ({target}) => {
    if (target.dataset.key === 'lockText') {
      readLockText(target, false);
      updateLockPreview();
      updateApply();
    }
  });
  dialog.addEventListener('focusout', ({target}) => {
    if (target === recording) endRecording();
    if (target.type === 'number' && !invalidNumbers.has(target.dataset.key)) target.value = draft[target.dataset.key];
  });
  dialog.addEventListener('keydown', event => {
    if (event.target.matches('[data-tab]') && !event.ctrlKey && !event.altKey && !event.metaKey) {
      const buttons = find('.pref-tabs').children;
      const i = Number(event.target.dataset.tab), n = buttons.length;
      const next = {ArrowLeft: (i + n - 1) % n, ArrowRight: (i + 1) % n, Home: 0, End: n - 1}[event.key];
      if (Number.isInteger(next)) {
        event.preventDefault();
        buttons[next].click();
      }
      return;
    }
    if (!recording || event.key === 'Tab') return;
    event.preventDefault();
    if (event.key === 'Escape') return endRecording();
    if (['Control','Alt','Shift','Meta'].includes(event.key)) return;
    const physicalKey = /^(?:Digit([0-9])|Key([A-Z]))$/.exec(event.code);
    const key = event.key === ' ' ? 'Space' : physicalKey?.[1] || physicalKey?.[2] || event.key.toUpperCase();
    const parts = [event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift'].filter(Boolean);
    if (event.metaKey || !parts.length || !/^(?:[A-Z0-9]|F(?:[1-9]|1[0-2])|Space)$/.test(key))
      return setError('请用 Ctrl、Alt 或 Shift 搭配字母、数字、空格或功能键');
    const combo = [...parts, key].join('+');
    if (/^(?:Ctrl\+[FDP]|Shift\+[1-5])$/.test(combo))
      return setError(`${combo} 已用于面板操作`);
    // Check conflicts between enabled modules on Save so two shortcuts can be swapped.
    draft[recording.dataset.hotkey] = combo;
    updateApply();
    setError('');
    endRecording();
  });
  dialog.addEventListener('cancel', event => {
    if (event.target !== dialog) return;
    event.preventDefault();
    const cleanup = find('[data-cancel-cleanup]');
    if (cleanup) return cleanup.click();
    cancel();
  });
  dialog.addEventListener('close', () => {
    if (!dialog.open) {
      undock();
      window.setTheme(saved.theme);
      dialog.replaceChildren();
    }
  });
  window.openSettings = (id = 'general') => {
    if (!dialog.open) {
      focusOwner = document.activeElement?.closest('.window');
      draft = structuredClone(saved);
      invalidNumbers.clear();
      pendingPassword = null;
      tabs = {};
      dialog.setAttribute('aria-label', '设置 - MT');
      dialog.innerHTML = `<nav aria-label="设置">
        <div class="pref-brand" tabindex="-1" autofocus><img src="../resources/logo.png" alt="MT">设置</div>
        ${Object.entries(pages).map(([id, [label, image]]) =>
          `<button data-page="${id}" aria-label="${label}">${icon(image, 17)}<span>${label}</span></button>`).join('')}
        </nav>
        <div class="pref-main">
          <header><div class="pref-heading"></div>
            <button class="pref-close" aria-label="关闭设置" data-cancel>${icon('x', 18)}</button>
          </header>
          <div class="pref-tabs" role="tablist"></div>
          <div class="pref-body" id="pref-content"></div>
          <footer><span class="pref-error" role="alert"></span>
            <button class="pref-btn" data-cancel>取消</button>
            <button class="pref-btn" data-apply disabled>应用</button>
            <button class="pref-btn pref-primary" data-save>保存</button>
          </footer>
        </div><dialog class="pref-editor" aria-label="手势规则"></dialog>`;
    }
    if (!dialog.open) dialog.showModal();
    navigate(Object.hasOwn(pages, id) ? id : 'general');
    find('.pref-brand').focus({preventScroll: true});
  };
})();
