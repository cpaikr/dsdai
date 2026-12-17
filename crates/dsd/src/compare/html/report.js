(function () {
  'use strict';
  var D = JSON.parse(document.getElementById('data').textContent);
  var body = document.body, pb = document.getElementById('pb'), po = document.getElementById('po');
  var tip = document.getElementById('tip'), desc = document.getElementById('desc'), pos = document.getElementById('pos');
  var map = document.getElementById('map'), view = null;
  var B = [].slice.call(pb.children), O = [].slice.call(po.children);
  var links = [].slice.call(document.querySelectorAll('nav a'));
  var STATUS = { changed: '변경', added: '추가', removed: '삭제', moved: '이동' };

  // Elements by change number, the base side's first.
  var at = D.map(function () { return []; });
  [].forEach.call(document.querySelectorAll('[data-d]'), function (e) { e.getAttribute('data-d').split(' ').forEach(function (n) { at[n].push(e); }); });
  // The change an element stands for: a cell merged over several one-sided
  // columns carries them all, and stands for the first.
  function num(e) { return parseInt(e.getAttribute('data-d'), 10); }
  // The changes the view shows, in order, and the current one (a change
  // number, or -1). `from` is where the next step starts without one; `gone`
  // is the current change F hid, whose section a section step leaves.
  var stops = [], cur = -1, from = 0, gone = -1;
  function shown(n) { return !D[n].fmt || !body.classList.contains('nofmt'); }

  // ---- layout: both panes line for line

  // Rows first, since they decide the heights of their blocks. All reads
  // come before all writes, so a long report is laid out only twice.
  var pairs = [];
  B.forEach(function (b, i) {
    var rows = b.querySelectorAll('tr[data-r]'), other = {};
    if (!rows.length) return;
    [].forEach.call(O[i].querySelectorAll('tr[data-r]'), function (tr) { other[tr.getAttribute('data-r')] = tr; });
    [].forEach.call(rows, function (tr) { var o = other[tr.getAttribute('data-r')]; if (o) pairs.push([tr, o]); });
  });
  pairs.forEach(function (p) { p.push(p[0].style.height, p[1].style.height); });
  function even(list, height) {
    var h = list.map(function (p) { return [height(p[0]), height(p[1])]; });
    list.forEach(function (p, k) {
      var m = Math.max(h[k][0], h[k][1]);
      if (m && h[k][0] !== m) p[0].style.height = m + 'px';
      if (m && h[k][1] !== m) p[1].style.height = m + 'px';
    });
  }
  var blocks = B.map(function (b, i) { return [b, O[i]]; });
  // DART's page is 600 to 640px wide: a pane a little narrower shows it
  // smaller rather than cut off, down to a size that still reads.
  var PAGE = 640, PADDING = 28;
  function layout() {
    var fit = Number(Math.min(1, Math.max(0.8, (pb.clientWidth - PADDING) / PAGE)).toFixed(3));
    body.style.setProperty('--fit', fit);
    blocks.forEach(function (p) { p[0].style.height = p[1].style.height = ''; });
    pairs.forEach(function (p) { p[0].style.height = p[2]; p[1].style.height = p[3]; });
    // Rows sit inside the zoomed page: their drawn height over the zoom is the
    // height their style sets, fractions kept, so pairs never drift apart.
    even(pairs, function (e) { return e.getBoundingClientRect().height / fit; });
    even(blocks, function (e) { return e.getBoundingClientRect().height; });
    drawMap();
    if (placed) place(placed);
  }

  // A scroll in either pane moves the other. The position written there is
  // remembered, so the echo it raises is not sent back.
  function follow(src, dst) {
    src.addEventListener('scroll', function () {
      var echo = src.echo; src.echo = null;
      if (!(echo && echo[0] === src.scrollTop && echo[1] === src.scrollLeft) &&
          (dst.scrollTop !== src.scrollTop || dst.scrollLeft !== src.scrollLeft)) {
        dst.scrollTop = src.scrollTop; dst.scrollLeft = src.scrollLeft;
        dst.echo = [dst.scrollTop, dst.scrollLeft];
      }
      showView();
      if (placed) place(placed);
    }, { passive: true });
  }

  // ---- tooltip

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  }
  function blank(t) { return t === '' || t == null ? '—' : t; }
  function describe(n) {
    var d = D[n], row = el('div', 'tip-diff s-' + d.s), head = el('div', 'tip-head');
    head.appendChild(el('span', 'tip-kind', d.kind));
    head.appendChild(el('span', 'tip-status', STATUS[d.s]));
    head.appendChild(el('span', 'tip-at', d.at));
    row.appendChild(head);
    if (d.parts) {
      // Both texts as one. The spoken labels stand in for the colours where
      // only the text is read, and a changed line break gets a sign.
      var text = el('p', 'tip-merged');
      d.parts.forEach(function (p) {
        if (p[0] === 'same') return text.appendChild(document.createTextNode(p[1]));
        var old = p[0] === 'old', edit = el(old ? 'del' : 'ins');
        edit.appendChild(el('span', 'spoken', old ? '[삭제: ' : '[추가: '));
        edit.appendChild(document.createTextNode(p[1].replace(/\n/g, old ? '↵' : '↵\n')));
        edit.appendChild(el('span', 'spoken', ']'));
        text.appendChild(edit);
      });
      row.appendChild(text);
    } else if (d.old !== undefined || d.new !== undefined) {
      var line = el('div', 'tip-values');
      line.appendChild(el('span', 'tip-old', blank(d.old)));
      line.appendChild(el('span', 'tip-arrow', '→'));
      line.appendChild(el('span', 'tip-new', blank(d.new)));
      row.appendChild(line);
    }
    if (d.dif) {
      var dif = el('div', 'tip-dif');
      dif.appendChild(el('span', null, '차이 ')).appendChild(el('b', null, d.dif));
      var rate = dif.appendChild(el('span', null, '증감률 '));
      rate.appendChild(el('b', null, d.rate || '—'));
      if (!d.rate) rate.appendChild(document.createTextNode(' (이전 값 0)'));
      row.appendChild(dif);
    }
    row.appendChild(el('div', 'tip-place', d.place));
    return row;
  }
  // The current change's element, and the one the tooltip is beside: the
  // same one, unless another change is hovered.
  var pinned = null, placed = null;
  function place(anchor) {
    placed = anchor;
    var r = anchor.getBoundingClientRect(), p = anchor.closest('.pane').getBoundingClientRect();
    // A change scrolled out of its pane takes its tooltip with it.
    tip.hidden = !r.height || r.bottom <= p.top || r.top >= p.bottom || r.right <= p.left || r.left >= p.right;
    if (tip.hidden) return;
    // Measured with the whole window to spread in, not from where it was.
    tip.style.left = '0';
    var w = tip.offsetWidth, h = tip.offsetHeight, y = r.bottom + 8;
    if (y + h > window.innerHeight - 8) y = r.top - h - 8;
    // Taller than the space above and below it (a whole table): inside it,
    // at the bottom, where it covers the least of what starts above.
    if (y < 8) y = Math.max(8, window.innerHeight - h - 16);
    tip.style.left = Math.min(Math.max(8, r.left), window.innerWidth - w - 8) + 'px';
    tip.style.top = y + 'px';
  }
  function show(n, anchor, pin) {
    tip.classList.toggle('pinned', !!pin);
    tip.textContent = '';
    tip.appendChild(describe(n));
    tip.scrollTop = 0;
    place(anchor);
  }
  function unpin() { pinned = placed = null; tip.hidden = true; tip.classList.remove('pinned'); }
  function light(n, cls) {
    [].forEach.call(document.querySelectorAll('.' + cls), function (e) { e.classList.remove(cls); });
    if (n >= 0) at[n].forEach(function (e) { e.classList.add(cls); });
  }

  // ---- stepping

  function counter() {
    var k = stops.indexOf(cur);
    pos.textContent = (k < 0 ? '–' : k + 1) + ' / ' + stops.length;
  }
  function select(n, scroll) {
    var e = at[n][0];
    if (!e) return;
    cur = n;
    light(n, 'cur');
    counter();
    here(D[n].sec);
    if (scroll) {
      still = true;
      // A moved row or table sits at two heights: the base side is shown.
      var pane = e.closest('.pane'), r = e.getBoundingClientRect(), p = pane.getBoundingClientRect();
      pane.scrollTop += r.top - p.top - pane.clientHeight / 3;
      if (r.left < p.left || r.right > p.left + pane.clientWidth) pane.scrollLeft += r.left - p.left - pane.clientWidth / 3;
    }
    pinned = e;
    show(n, e, true);
    desc.textContent = tip.innerText;
  }
  function step(d) {
    if (!stops.length) return;
    var k = stops.indexOf(cur);
    if (k < 0) {
      // The first change from `from` on, or the last before it.
      k = stops.findIndex(function (n) { return n >= from; });
      if (k < 0) k = stops.length;
      if (d < 0) k--;
    } else k += d;
    select(stops[(k + stops.length) % stops.length], true);
  }
  // The first change of the next or previous section with one. From a change
  // (the current one, or the one F hid) the step leaves its section; from a
  // section's heading, the next step enters it.
  function stepSection(d) {
    var starts = stops.filter(function (n, k) { return !k || D[n].sec !== D[stops[k - 1]].sec; });
    if (!starts.length) return;
    var ref = cur >= 0 ? cur : gone, next, prev = -1;
    var ahead = ref >= 0 ? function (n) { return D[n].sec > D[ref].sec; } : function (n) { return n >= from; };
    var behind = ref >= 0 ? function (n) { return D[n].sec < D[ref].sec; } : function (n) { return n < from; };
    next = starts.findIndex(ahead);
    starts.forEach(function (n, j) { if (behind(n)) prev = j; });
    if (d > 0) select(starts[next < 0 ? 0 : next], true);
    else select(starts[prev < 0 ? starts.length - 1 : prev], true);
  }
  function here(s) {
    links.forEach(function (a) {
      var on = Number(a.getAttribute('data-s')) === s;
      if (on === a.classList.contains('here')) return;
      a.classList.toggle('here', on);
      if (on) {
        a.setAttribute('aria-current', 'location');
        var run = a.closest('details'); if (run) run.open = true;
        a.scrollIntoView({ block: 'nearest' });
      } else a.removeAttribute('aria-current');
    });
  }
  links.forEach(function (a) {
    a.onclick = function (e) {
      e.preventDefault();
      var s = Number(a.getAttribute('data-s'));
      var h = pb.querySelector('.sec[data-s="' + s + '"]');
      // An unchanged section is not in the changes-only view: leave it.
      if (!h.offsetParent) { only.checked = false; setOnly(); }
      unpin(); light(-1, 'cur'); cur = gone = -1; counter(); here(s);
      from = D.findIndex(function (d) { return d.sec >= s; });
      if (from < 0) from = D.length;
      pb.scrollTop += h.getBoundingClientRect().top - pb.getBoundingClientRect().top;
    };
  });

  // ---- the view: what is shown, and what each count says of it

  function tally() {
    stops = D.map(function (_, n) { return n; }).filter(function (n) { return shown(n) && at[n].length; });
    var bySec = {}, byStatus = {};
    stops.forEach(function (n) { var d = D[n]; bySec[d.sec] = (bySec[d.sec] || 0) + 1; byStatus[d.s] = (byStatus[d.s] || 0) + 1; });
    links.forEach(function (a) {
      var k = bySec[a.getAttribute('data-s')];
      a.querySelector('.n').textContent = k || '';
      a.classList.toggle('quiet', !k);
    });
    [].forEach.call(document.querySelectorAll('[data-count]'), function (c) { c.querySelector('b').textContent = byStatus[c.getAttribute('data-count')] || 0; });
    // A block or heading whose every change is hidden reads as unchanged.
    blocks.forEach(function (p) {
      var quiet;
      if (p[0].classList.contains('sec')) quiet = !bySec[p[0].getAttribute('data-s')];
      else {
        var marks = [].slice.call(p[0].querySelectorAll('[data-d]')).concat([].slice.call(p[1].querySelectorAll('[data-d]')));
        quiet = marks.length > 0 && !marks.some(function (e) { return shown(num(e)); });
      }
      p[0].classList.toggle('quiet', quiet); p[1].classList.toggle('quiet', quiet);
    });
    counter();
  }
  var only = document.getElementById('only'), fmt = document.getElementById('fmt');
  // Keeps the current change where it is while the view around it changes.
  function keep(change) {
    var e = cur >= 0 && shown(cur) ? at[cur][0] : null;
    change();
    layout();
    if (e) select(cur, true);
  }
  function setOnly() { body.classList.toggle('only', only.checked); layout(); }
  only.onchange = function () { keep(function () { body.classList.toggle('only', only.checked); }); };
  fmt.onchange = function () {
    body.classList.toggle('nofmt', !fmt.checked);
    if (cur >= 0 && !shown(cur)) { from = gone = cur; cur = -1; light(-1, 'cur'); pinned = null; }
    if (hovered >= 0 && !shown(hovered)) { hovered = -1; light(-1, 'hov'); }
    tally();
    if (body.classList.contains('only')) keep(function () {}); else drawMap();
    // The tooltip stays with what is still shown: the hovered change, else the
    // current one.
    if (hovered >= 0) show(hovered, hoverAt, false);
    else if (pinned) show(cur, pinned, true);
    else unpin();
  };
  if (!D.some(function (d) { return d.fmt; })) fmt.disabled = true;
  document.getElementById('next').onclick = function () { step(1); };
  document.getElementById('prev').onclick = function () { step(-1); };

  // ---- the map

  function drawMap() {
    map.textContent = '';
    var H = pb.scrollHeight || 1, top = pb.getBoundingClientRect().top - pb.scrollTop, otop = po.getBoundingClientRect().top - po.scrollTop;
    var marks = document.createDocumentFragment();
    stops.forEach(function (n) {
      var e = at[n][0], r = e.getBoundingClientRect();
      if (!r.height) return;
      var m = el('i', D[n].s);
      m.style.top = (r.top - (pb.contains(e) ? top : otop)) / H * 100 + '%';
      m.style.height = r.height / H * 100 + '%';
      marks.appendChild(m);
    });
    map.appendChild(marks);
    view = map.appendChild(el('b'));
    showView();
  }
  function showView() {
    if (!view) return;
    var H = pb.scrollHeight || 1;
    view.style.top = pb.scrollTop / H * 100 + '%';
    view.style.height = pb.clientHeight / H * 100 + '%';
  }
  map.onclick = function (e) {
    pb.scrollTop = (e.clientY - map.getBoundingClientRect().top) / map.clientHeight * pb.scrollHeight - pb.clientHeight / 2;
  };

  // ---- input

  function target(e) {
    var t = e.target.closest && e.target.closest('[data-d]');
    // Inside a moved row, a hidden spelling difference gives way to the row.
    while (t && !shown(num(t))) t = t.parentElement && t.parentElement.closest('[data-d]');
    return t;
  }
  document.addEventListener('click', function (e) {
    var t = target(e);
    if (!t || String(window.getSelection())) return;
    select(num(t), false);
    // The tooltip belongs where the reader clicked, on either side.
    pinned = t;
    place(t);
  });
  // A step scrolls the page under a resting pointer; that is not a hover.
  var hovered = -1, hoverAt = null, still = false, mx = -1, my = -1;
  document.addEventListener('mouseover', function (e) {
    if (still && e.clientX === mx && e.clientY === my) return;
    still = false; mx = e.clientX; my = e.clientY;
    if (tip.contains(e.target)) return;
    var t = target(e), n = t ? num(t) : -1;
    if (n === hovered) return;
    hovered = n; hoverAt = t;
    light(n, 'hov');
    if (n >= 0) show(n, t, false);
    else if (pinned) show(cur, pinned, true);
    else unpin();
  });
  document.addEventListener('mousemove', function (e) { mx = e.clientX; my = e.clientY; }, { passive: true });
  // The letter typed, or with a Korean input method on (which reports N as
  // ㅜ or Process) the key's place on the keyboard.
  function letter(e) { return /^[a-z]$/i.test(e.key) ? e.key.toLowerCase() : /^Key[A-Z]$/.test(e.code || '') ? e.code.slice(3).toLowerCase() : ''; }
  document.addEventListener('keydown', function (e) {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === 'Escape') { unpin(); return; }
    var k = letter(e), go = e.shiftKey ? stepSection : step;
    if (k === 'n' || k === 'j') go(1);
    else if (k === 'p' || k === 'k') go(-1);
    else if (k === 'f') { if (!fmt.disabled) fmt.click(); }
    else return;
    e.preventDefault();
  });

  follow(pb, po); follow(po, pb);
  tally();
  layout();
  var width = pb.clientWidth, timer = 0;
  window.addEventListener('resize', function () {
    clearTimeout(timer);
    timer = setTimeout(function () { if (pb.clientWidth !== width) { width = pb.clientWidth; layout(); } else { drawMap(); if (placed) place(placed); } }, 150);
  });
  if (document.fonts && document.fonts.ready) document.fonts.ready.then(layout);
})();
