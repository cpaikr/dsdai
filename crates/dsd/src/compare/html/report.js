(function () {
  'use strict';
  var D = JSON.parse(document.getElementById('data').textContent);
  var body = document.body, pb = document.getElementById('pb'), po = document.getElementById('po');
  var tip = document.getElementById('tip'), desc = document.getElementById('desc'), pos = document.getElementById('pos');
  var strip = document.getElementById('map'), view = null;
  var B = [].slice.call(pb.children), O = [].slice.call(po.children);
  var links = [].slice.call(document.querySelectorAll('nav a'));
  var STATUS = { changed: '변경', added: '추가', removed: '삭제', moved: '이동' };

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  }
  function numbers(e) { return e.getAttribute('data-d').split(' ').map(Number); }

  // Elements by change number, the base side's first. A cell merged over
  // several one-sided columns carries them all.
  var at = D.map(function () { return []; });
  var marks = [].slice.call(document.querySelectorAll('.pane [data-d]'));
  marks.forEach(function (e) { numbers(e).forEach(function (n) { at[n].push(e); }); });
  // Each block's section, from the heading before it.
  var secOf = new Map(), heads = B.filter(function (b) { return b.classList.contains('sec'); });
  [B, O].forEach(function (list) {
    var s = 0;
    list.forEach(function (b) {
      if (b.classList.contains('sec')) s = Number(b.getAttribute('data-s'));
      secOf.set(b, s);
    });
  });
  function sectionOf(e) { return secOf.get(e.closest('.blk')); }

  // The changes the view shows, in order, and the current one (a change
  // number, or -1). `from` is where the next step starts without one; `gone`
  // is the current change F hid, whose section a section step leaves.
  var stops = [], cur = -1, from = 0, gone = -1;
  function shown(n) { return !D[n].fmt || !body.classList.contains('nofmt'); }
  // The tone a change is drawn in, and the one a group of them shares.
  function tone(n) { return D[n].fmt ? 'fmt' : D[n].s; }
  function toneOf(list) {
    var first = tone(list[0]);
    return list.every(function (n) { return tone(n) === first; }) ? first : 'changed';
  }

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
  // smaller rather than cut off, down to a size that still reads. A block
  // pads it by its gutter and right margin.
  var PAGE = 640, PADDING = 50;
  function layout() {
    var fit = Number(Math.min(1, Math.max(0.8, (pb.clientWidth - PADDING) / PAGE)).toFixed(3));
    body.style.setProperty('--fit', fit);
    blocks.forEach(function (p) { p[0].style.height = p[1].style.height = ''; });
    pairs.forEach(function (p) { p[0].style.height = p[2]; p[1].style.height = p[3]; });
    // Rows sit inside the zoomed page: their drawn height over the zoom is the
    // height their style sets, fractions kept, so pairs never drift apart.
    even(pairs, function (e) { return e.getBoundingClientRect().height / fit; });
    even(blocks, function (e) { return e.getBoundingClientRect().height; });
    placeTags();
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
      if (!tracking) tracking = requestAnimationFrame(track);
    }, { passive: true });
  }

  // ---- number tags

  // Every mark carries the numbers of its changes among those shown, the
  // ones the stepper counts by: "4", "4 ~ 6" for a run, or "4 외 2" where
  // others come between. A table has one tag for every change in it; its
  // rows and cells keep theirs back until hovered or current, so a table of
  // changed figures stays readable.
  var tags = [], hovered = [];
  var layers = [pb, po].map(function (p) { return p.appendChild(el('div', 'tags')); });
  function label(list) {
    var first = stops.indexOf(list[0]) + 1, last = stops.indexOf(list[list.length - 1]) + 1;
    if (list.length === 1) return String(first);
    return last - first === list.length - 1 ? first + ' ~ ' + last : first + ' 외 ' + (list.length - 1);
  }
  function make(list, side) {
    var t = el('span', 'tag tone ' + toneOf(list), label(list));
    t.setAttribute('aria-hidden', 'true');
    t.setAttribute('data-d', list.join(' '));
    return layers[side].appendChild(t);
  }
  function byNumber(a, b) { return a - b; }
  function tag() {
    tags.forEach(function (t) { t.el.remove(); });
    tags = [];
    var tables = new Map();
    marks.forEach(function (mark) {
      var list = numbers(mark).filter(shown).sort(byNumber);
      if (!list.length) return;
      var side = pb.contains(mark) ? 0 : 1, part = !!mark.closest('table.dsd');
      tags.push({ el: make(list, side), mark: mark, list: list, side: side, held: part, row: mark.tagName === 'TR' });
      if (part) {
        // The block's own table, not one nested in a cell of it.
        var table = mark.closest('.in').querySelector('table.dsd');
        tables.set(table, (tables.get(table) || []).concat(list));
      }
    });
    tables.forEach(function (list, table) {
      list = list.filter(function (n, i) { return list.indexOf(n) === i; }).sort(byNumber);
      table.classList.toggle('dense', list.length > 24);
      var side = pb.contains(table) ? 0 : 1, name = table.closest('.in').querySelector('.loc');
      tags.push({ el: make(list, side), mark: name || table, list: list, side: side, table: true, after: !!name });
    });
    tagged();
  }
  // Each tag hangs in the gutter left of its block or row, level with its
  // top, and below any tag already there; a cell's lies over its corner, and
  // a table's follows its name ("T3"), as a range is wider than the gutter.
  // Everything is measured before anything moves.
  function placeTags() {
    var origin = [pb, po].map(function (p) {
      var r = p.getBoundingClientRect();
      return { x: r.left + p.clientLeft - p.scrollLeft, y: r.top + p.clientTop - p.scrollTop };
    });
    tags.forEach(function (t) {
      t.r = t.mark.getClientRects().length ? t.mark.getBoundingClientRect() : null;
      t.w = t.el.offsetWidth;
      t.h = t.el.offsetHeight;
    });
    var kept = [[], []];
    tags.forEach(function (t) {
      t.el.classList.toggle('away', !t.r);
      // A hidden mark's tag waits at the corner, where it cannot lengthen
      // the pane.
      if (!t.r) return void (t.el.style.left = t.el.style.top = '0');
      var o = origin[t.side], cell = t.held && !t.row;
      var x = Math.max(2, t.after ? t.r.right - o.x + 6 : t.r.left - o.x + (cell ? 1 : -t.w - 4));
      var y = t.r.top - o.y + (cell ? 1 : t.after ? (t.r.height - t.h) / 2 : 0);
      if (!t.held) {
        var others = kept[t.side];
        var covered = function () {
          for (var i = others.length - 1; i >= 0; i--) {
            var k = others[i];
            if (x < k.x + k.w && k.x < x + t.w && y < k.y + k.h && k.y < y + t.h) return k;
          }
          return null;
        };
        for (var hit = covered(); hit; hit = covered()) y = hit.y + hit.h + 2;
        others.push({ x: x, y: y, w: t.w, h: t.h });
      }
      t.el.style.left = x + 'px';
      t.el.style.top = y + 'px';
      t.el.classList.toggle('held', !!t.held);
    });
  }
  // The tags of the hovered and the current change show even when held.
  function tagged() {
    tags.forEach(function (t) {
      var now = !t.table && t.list.indexOf(cur) >= 0;
      t.el.classList.toggle('cur', now);
      t.el.classList.toggle('on', now || t.list.some(function (n) { return hovered.indexOf(n) >= 0; }));
    });
  }

  // ---- the card

  function value(v) { return v == null || v === '' ? '(없음)' : v; }
  // Read out but not seen: what the strike and the tints say by sight.
  function spoken(text) { return el('span', 'spoken', text); }
  function both(v, side, cls) {
    var e = el('span', cls);
    e.appendChild(spoken(side));
    e.appendChild(document.createTextNode(value(v)));
    return e;
  }
  function describe(n) {
    var d = D[n], row = el('div', 'tip-diff tone ' + tone(n)), head = el('div', 'tip-head');
    var k = stops.indexOf(n);
    if (k >= 0) head.appendChild(el('span', 'tag', k + 1));
    head.appendChild(el('span', 'tip-kind', d.kind));
    head.appendChild(el('span', 'tip-status', STATUS[d.s]));
    if (d.at) head.appendChild(el('span', 'tip-at', d.at));
    row.appendChild(head);
    if (d.parts) {
      // Both texts as one. The spoken labels stand in for the colours where
      // only the text is read, and a changed line break gets a sign.
      var text = el('p', 'tip-merged');
      d.parts.forEach(function (p) {
        if (p[0] === 'same') return text.appendChild(document.createTextNode(p[1]));
        var old = p[0] === 'old', edit = el(old ? 'del' : 'ins');
        edit.appendChild(spoken(old ? '[삭제: ' : '[추가: '));
        edit.appendChild(document.createTextNode(p[1].replace(/\n/g, old ? '↵' : '↵\n')));
        edit.appendChild(spoken(']'));
        text.appendChild(edit);
      });
      row.appendChild(text);
    } else if (d.old !== undefined || d.new !== undefined) {
      var line = el('div', 'tip-values');
      line.appendChild(both(d.old, '이전 ', 'tip-old'));
      line.appendChild(both(d.new, '이후 ', 'tip-new'));
      row.appendChild(line);
    }
    if (d.dif) {
      // Both sides are one number: their difference and its rate.
      var dif = el('div', 'tip-dif');
      dif.appendChild(el('span', null, '차이 ')).appendChild(el('b', null, d.dif));
      var rate = dif.appendChild(el('span', null, '증감률 '));
      rate.appendChild(el('b', null, d.rate || '계산 불가'));
      if (!d.rate) rate.appendChild(document.createTextNode(' (이전 값 0)'));
      row.appendChild(dif);
    }
    row.appendChild(el('div', 'tip-place', d.place));
    return row;
  }
  // The current change's element, and the one the card is beside: the same
  // one, unless another change is hovered.
  var pinned = null, placed = null;
  function place(anchor) {
    placed = anchor;
    var r = anchor.getBoundingClientRect(), p = anchor.closest('.pane').getBoundingClientRect();
    // A change scrolled out of its pane takes its card with it.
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
  function show(list, anchor, pin) {
    tip.classList.toggle('pinned', !!pin);
    tip.textContent = '';
    list.slice(0, 4).forEach(function (n) { tip.appendChild(describe(n)); });
    if (list.length > 4) tip.appendChild(el('div', 'tip-more', '외 ' + (list.length - 4) + '건'));
    tip.scrollTop = 0;
    place(anchor);
  }
  function unpin() { pinned = placed = null; tip.hidden = true; tip.classList.remove('pinned'); }
  function light(list, cls) {
    [].forEach.call(document.querySelectorAll('.pane .' + cls), function (e) { e.classList.remove(cls); });
    list.forEach(function (n) { at[n].forEach(function (e) { e.classList.add(cls); }); });
    if (cls === 'hov') hovered = list;
    tagged();
  }

  // ---- stepping

  function counter() {
    var k = stops.indexOf(cur);
    pos.textContent = stops.length ? (k < 0 ? '-' : k + 1) + ' / ' + stops.length : '변경 없음';
  }
  // `chosen` is the element the reader clicked; a step shows the later side's.
  // The card reads as the change's result, so it opens on the later
  // document, unless the reader chose a mark on the earlier one or only
  // the earlier one has it (as pptdif does).
  function anchor(n) {
    return at[n].filter(function (e) { return po.contains(e); })[0] || at[n][0];
  }
  function select(n, scroll, chosen) {
    var e = chosen || anchor(n);
    if (!e) return;
    unspot();
    cur = n;
    light([n], 'cur');
    counter();
    if (scroll) {
      still = true;
      // A moved row or table sits at two heights: the later side is shown.
      var pane = e.closest('.pane'), r = e.getBoundingClientRect(), p = pane.getBoundingClientRect();
      pane.scrollTop += r.top - p.top - pane.clientHeight / 3;
      if (r.left < p.left || r.right > p.left + pane.clientWidth) pane.scrollLeft += r.left - p.left - pane.clientWidth / 3;
    }
    pinned = e;
    show([n], e, true);
    desc.textContent = tip.innerText;
    here(D[n].sec);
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

  // ---- where you are in the section list

  // The row of section `s`, or for an unchanged section the list shows only
  // as part of a run, that run's line. Only the list scrolls to it.
  var row = null, atSec = -1;
  function here(s) {
    atSec = s;
    var link = links[s];
    if (link && !link.offsetHeight && link.closest('.run')) link = link.closest('.run').querySelector('.fold');
    if (!link || link === row) return;
    if (row) {
      row.classList.remove('here');
      row.removeAttribute('aria-current');
    }
    row = link;
    link.classList.add('here');
    link.setAttribute('aria-current', 'location');
    var nav = link.closest('nav'), r = link.getBoundingClientRect(), n = nav.getBoundingClientRect();
    if (r.height && (r.top < n.top || r.bottom > n.bottom)) nav.scrollTop += r.top - n.top - n.height / 2;
  }
  // The section of the current change or search match while it is on
  // screen, else the one a third of the way down the panes.
  var tracking = 0;
  function track() {
    tracking = 0;
    var on = spot || pinned;
    if (on) {
      var r = on.getBoundingClientRect(), p = on.closest('.pane').getBoundingClientRect();
      if (r.height && r.bottom > p.top && r.top < p.bottom) return here(sectionOf(on));
    }
    var line = pb.getBoundingClientRect().top + pb.clientHeight / 3, s = 0;
    for (var i = 0; i < heads.length; i++) {
      if (!heads[i].offsetHeight) continue;
      if (heads[i].getBoundingClientRect().top > line) break;
      s = Number(heads[i].getAttribute('data-s'));
    }
    here(s);
  }
  links.forEach(function (a) {
    a.onclick = function (e) {
      e.preventDefault();
      var s = Number(a.getAttribute('data-s'));
      var h = pb.querySelector('.sec[data-s="' + s + '"]');
      // An unchanged section is not in the changes-only view: leave it.
      if (!h.offsetParent) { only.checked = false; setOnly(); }
      cur = gone = -1; unpin(); light([], 'cur'); counter();
      from = D.findIndex(function (d) { return d.sec >= s; });
      if (from < 0) from = D.length;
      pb.scrollTop += h.getBoundingClientRect().top - pb.getBoundingClientRect().top;
      here(s);
    };
  });
  [].forEach.call(document.querySelectorAll('nav .fold'), function (f) {
    f.onclick = function () {
      f.setAttribute('aria-expanded', String(f.parentNode.classList.toggle('open')));
      if (atSec >= 0) here(atSec);
    };
  });

  // ---- the view: what is shown, and what each count says of it

  function tally() {
    stops = D.map(function (_, n) { return n; }).filter(function (n) { return shown(n) && at[n].length; });
    var bySec = {}, byTone = {};
    stops.forEach(function (n) {
      (bySec[D[n].sec] = bySec[D[n].sec] || []).push(n);
      byTone[tone(n)] = (byTone[tone(n)] || 0) + 1;
    });
    // A section's count, after the one status all its changes share where
    // that says more than "changed".
    links.forEach(function (a) {
      var list = bySec[a.getAttribute('data-s')], n = a.querySelector('.n');
      n.textContent = '';
      a.classList.toggle('quiet', !list);
      if (!list) return;
      var t = toneOf(list);
      if (t !== 'changed') n.appendChild(el('span', 'tone ' + t, t === 'fmt' ? '표기' : STATUS[t]));
      n.appendChild(document.createTextNode(list.length));
    });
    [].forEach.call(document.querySelectorAll('[data-count]'), function (c) {
      var k = byTone[c.getAttribute('data-count')] || 0;
      c.querySelector('b').textContent = k;
      c.hidden = !k;
    });
    // A block or heading whose every change is hidden reads as unchanged.
    blocks.forEach(function (p) {
      var quiet;
      if (p[0].classList.contains('sec')) quiet = !bySec[p[0].getAttribute('data-s')];
      else {
        var all = [].slice.call(p[0].querySelectorAll('[data-d]')).concat([].slice.call(p[1].querySelectorAll('[data-d]')));
        quiet = all.length > 0 && !all.some(function (e) { return numbers(e).some(shown); });
      }
      p[0].classList.toggle('quiet', quiet); p[1].classList.toggle('quiet', quiet);
    });
    counter();
    tag();
  }
  var only = document.getElementById('only'), fmt = document.getElementById('fmt');
  // Keeps the current change where it is while the view around it changes.
  function keep(change) {
    var e = cur >= 0 && shown(cur) ? pinned || at[cur][0] : null;
    change();
    layout();
    if (e) select(cur, true, e);
    track();
  }
  // A search of everything looks in unchanged parts too, so for as long as
  // it lasts the changes-only view waits.
  function setOnly() {
    var all = !!words && !within.checked, on = only.checked && !all;
    only.disabled = all;
    if (body.classList.contains('only') !== on) keep(function () { body.classList.toggle('only', on); });
  }
  only.onchange = setOnly;
  fmt.onchange = function () {
    body.classList.toggle('nofmt', !fmt.checked);
    if (cur >= 0 && !shown(cur)) { from = gone = cur; cur = -1; light([], 'cur'); pinned = null; }
    // The tags are about to be redrawn, so a hovered one lets go; the pointer
    // finds its successor when it next moves.
    if (hoverAt && hoverAt.classList.contains('tag')) { hoverAt = null; hoverKey = ''; }
    light(hoverAt ? hovered.filter(shown) : [], 'hov');
    placed = null;
    tally();
    if (body.classList.contains('only')) keep(function () {});
    else { placeTags(); drawMap(); }
    // The card stays with what is still shown: the hovered change, else the
    // current one, renumbered.
    if (pinned) {
      show([cur], pinned, true);
      desc.textContent = tip.innerText;
    }
    if (hovered.length) show(hovered, hoverAt, false);
    else if (!pinned) unpin();
    if (words) search();
  };
  if (!D.some(function (d) { return d.fmt; })) fmt.disabled = true;
  document.getElementById('next').onclick = function () { step(1); };
  document.getElementById('prev').onclick = function () { step(-1); };

  // The panel: hidden, the panes take its width.
  var panel = document.getElementById('panel');
  panel.onclick = function () {
    var hidden = body.classList.toggle('no-panel');
    panel.setAttribute('aria-expanded', String(!hidden));
    keep(function () {});
  };

  // ---- the map

  function drawMap() {
    strip.textContent = '';
    var H = pb.scrollHeight || 1, top = pb.getBoundingClientRect().top - pb.scrollTop, otop = po.getBoundingClientRect().top - po.scrollTop;
    var all = document.createDocumentFragment();
    stops.forEach(function (n) {
      var e = at[n][0], r = e.getBoundingClientRect();
      if (!r.height) return;
      var m = el('i', 'tone ' + tone(n));
      m.style.top = (r.top - (pb.contains(e) ? top : otop)) / H * 100 + '%';
      m.style.height = r.height / H * 100 + '%';
      all.appendChild(m);
    });
    strip.appendChild(all);
    view = strip.appendChild(el('b'));
    showView();
  }
  function showView() {
    if (!view) return;
    var H = pb.scrollHeight || 1;
    view.style.top = pb.scrollTop / H * 100 + '%';
    view.style.height = pb.clientHeight / H * 100 + '%';
  }
  strip.onclick = function (e) {
    pb.scrollTop = (e.clientY - strip.getBoundingClientRect().top) / strip.clientHeight * pb.scrollHeight - pb.clientHeight / 2;
  };

  // ---- search

  // Every paragraph and cell, in both documents, that has the words, or only
  // those that changed. Commas in figures do not matter, nor does case. The
  // matches are coloured in place, the list shows the sections that have
  // them, and Enter steps through them.
  var query = document.getElementById('find'), within = document.getElementById('findin'), found = document.getElementById('found');
  var words = '', hits = [], hit = -1, spot = null, split = '';
  // Each text as searched, read once: the documents never change. A cell
  // that holds a table is searched through that table's cells.
  var texts = [].map.call(document.querySelectorAll('.pane .p, .pane table.dsd :is(td, th):not(:has(table))'), function (e) { return { el: e, text: null }; });
  // The text as searched, and where each of its characters stands.
  function plain(root) {
    var walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT), chars = '', where = [];
    for (var node = walk.nextNode(); node; node = walk.nextNode()) {
      for (var i = 0; i < node.length; i++) {
        chars += node.data[i];
        where.push([node, i]);
      }
    }
    var out = '', places = [];
    for (var c = 0; c < chars.length; c++) {
      if (chars[c] === ',' && /\d/.test(chars[c - 1] || '') && /\d/.test(chars[c + 1] || '')) continue;
      var low = chars[c].toLowerCase();
      out += low.length === 1 ? low : chars[c];
      places.push(where[c]);
    }
    return { text: out, places: places };
  }
  // Text is changed where a shown change marks it or what holds it; one
  // that only moved has the same text.
  function changed(e) {
    for (var p = e.closest('.d'); p; p = p.parentElement && p.parentElement.closest('.d')) {
      if (numbers(p).some(function (n) { return shown(n) && D[n].s !== 'moved'; })) return true;
    }
    return false;
  }
  function paint(name, ranges) {
    if (!window.Highlight || !CSS.highlights) return;
    var lit = new Highlight();
    ranges.forEach(function (r) { lit.add(r); });
    CSS.highlights.set(name, lit);
  }
  function unspot() {
    if (!spot) return;
    spot.classList.remove('spot');
    spot = null;
    paint('spot', []);
  }
  // Typing searches once it pauses; whatever needs the result now asks for it.
  var waiting = 0;
  function later() {
    clearTimeout(waiting);
    waiting = setTimeout(search, 150);
  }
  function search() {
    clearTimeout(waiting);
    waiting = 0;
    words = query.value.trim().toLowerCase().replace(/(\d),(?=\d)/g, '$1');
    body.classList.toggle('finding', !!words);
    hits = [];
    hit = -1;
    unspot();
    var old = 0, now = 0;
    if (words) texts.forEach(function (t) {
      if (t.text === null) t.text = plain(t.el).text;
      var i = t.text.indexOf(words);
      if (i < 0 || within.checked && !changed(t.el)) return;
      var places = plain(t.el).places;
      for (; i >= 0; i = t.text.indexOf(words, i + words.length)) {
        var a = places[i], z = places[i + words.length - 1];
        // Static, as a live range would slow every later change to the page.
        hits.push({ el: t.el, range: new StaticRange({ startContainer: a[0], startOffset: a[1], endContainer: z[0], endOffset: z[1] + 1 }) });
        if (pb.contains(t.el)) old++; else now++;
      }
    });
    split = '이전 ' + old + ', 이후 ' + now;
    paint('found', hits.map(function (h) { return h.range; }));
    // The list: how many matches each section has, and only those with any.
    [].forEach.call(document.querySelectorAll('nav .f'), function (e) { e.remove(); });
    var per = {};
    hits.forEach(function (h) { var s = sectionOf(h.el); per[s] = (per[s] || 0) + 1; });
    links.forEach(function (a, s) {
      a.classList.toggle('hit', !!per[s]);
      if (per[s]) a.appendChild(el('span', 'f', per[s]));
    });
    report();
    setOnly();
    if (atSec >= 0) here(atSec);
  }
  function report() {
    body.classList.toggle('matched', hits.length > 0);
    if (!words) return void (found.textContent = '');
    found.textContent = !hits.length ? '없음' : (hit < 0 ? '' : (hit + 1) + ' / ' + hits.length + '  ') + split;
  }
  function seek(d) {
    if (waiting) search();
    if (!hits.length) return;
    hit = hit < 0 ? (d > 0 ? 0 : hits.length - 1) : (hit + d + hits.length) % hits.length;
    unspot();
    unpin();
    spot = hits[hit].el;
    spot.classList.add('spot');
    paint('spot', [hits[hit].range]);
    still = true;
    // Centre the match itself: in a long paragraph or tall cell it can sit
    // far below the element's top. One live range per step costs nothing.
    var at = hits[hit].range, occ = document.createRange();
    occ.setStart(at.startContainer, at.startOffset);
    occ.setEnd(at.endContainer, at.endOffset);
    var pane = spot.closest('.pane'), r = occ.getBoundingClientRect(), p = pane.getBoundingClientRect();
    pane.scrollTop += r.top - p.top - pane.clientHeight / 2;
    if (r.left < p.left || r.right > p.left + pane.clientWidth) pane.scrollLeft += r.left - p.left - pane.clientWidth / 3;
    report();
    track();
  }
  function clear() {
    query.value = '';
    search();
  }
  query.oninput = later;
  within.onchange = search;
  var ended = false, ending = 0;
  query.addEventListener('compositionend', function () {
    if (ended) ending = setTimeout(function () { seek(1); }, 60);
    ended = false;
  });
  query.onkeydown = function (e) {
    // An Enter that ends a Korean syllable also searches. Some input methods
    // send a plain Enter after it, which then stands for both.
    if (e.isComposing) {
      ended = e.key === 'Enter' || e.code === 'Enter';
      return;
    }
    clearTimeout(ending);
    if (e.key === 'Enter') seek(e.shiftKey ? -1 : 1);
    else if (e.key === 'Escape') {
      clear();
      query.blur();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };

  // ---- input

  // The element a pointer is on that stands for a shown change: inside a
  // moved row, a hidden 표기 difference gives way to the row.
  function target(e) {
    var t = e.target.closest && e.target.closest('[data-d]');
    while (t && !numbers(t).some(shown)) t = t.parentElement && t.parentElement.closest('[data-d]');
    return t;
  }
  document.addEventListener('click', function (e) {
    var t = target(e);
    if (!t || String(window.getSelection())) return;
    // The card belongs where the reader clicked, on either side, even on a
    // lower cell of a changed column; a number tag stands for its first mark
    // in that pane.
    var n = numbers(t).filter(shown)[0], pane = t.closest('.pane');
    select(n, false, t.classList.contains('tag') ? at[n].filter(function (x) { return x.closest('.pane') === pane; })[0] : t);
  });
  // A step scrolls the page under a resting pointer; that is not a hover.
  var hoverKey = '', hoverAt = null, still = false, mx = -1, my = -1;
  document.addEventListener('mouseover', function (e) {
    if (still && e.clientX === mx && e.clientY === my) return;
    still = false; mx = e.clientX; my = e.clientY;
    // Inside the card, keep it as it is so long values can be scrolled.
    if (tip.contains(e.target)) return;
    var t = target(e), list = t ? numbers(t).filter(shown) : [], key = list.join(' ');
    if (key === hoverKey) return;
    hoverKey = key; hoverAt = t;
    light(list, 'hov');
    if (list.length) show(list, t, false);
    else if (pinned) show([cur], pinned, true);
    else unpin();
  });
  document.addEventListener('mousemove', function (e) { mx = e.clientX; my = e.clientY; }, { passive: true });
  // The letter typed, or with a Korean input method on (which reports J as
  // ㅓ or Process) the key's place on the keyboard.
  function letter(e) { return /^[a-z]$/i.test(e.key) ? e.key.toLowerCase() : /^Key[A-Z]$/.test(e.code || '') ? e.code.slice(3).toLowerCase() : ''; }
  // A focused switch (once clicked) takes no text, so it keeps the keys.
  function typing(t) { return t.isContentEditable || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || (t.tagName === 'INPUT' && t.type !== 'checkbox'); }
  document.addEventListener('keydown', function (e) {
    // Ctrl+B is the panel's key in other programs, so it answers here too.
    if (e.code === 'KeyB' && (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey) {
      e.preventDefault();
      return panel.click();
    }
    // The search's scope changes from inside its field too, so its key is
    // one that types nothing.
    if (e.code === 'KeyC' && e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
      e.preventDefault();
      return within.click();
    }
    if (typing(e.target) || e.ctrlKey || e.metaKey || e.altKey) return;
    var k = letter(e), go = e.shiftKey ? stepSection : step;
    if (k === 'j') go(1);
    else if (k === 'k') go(-1);
    else if (e.shiftKey) return;
    else if (k === 'o') { if (!only.disabled) only.click(); }
    else if (k === 'f') { if (!fmt.disabled) fmt.click(); }
    else if (k === 'b') panel.click();
    else if (e.key === '/' || e.code === 'Slash') query.select();
    else if (e.key === 'Escape') {
      if (words || waiting) clear();
      unpin();
    }
    else return;
    e.preventDefault();
  });

  follow(pb, po); follow(po, pb);
  tally();
  layout();
  track();
  var width = pb.clientWidth, timer = 0;
  window.addEventListener('resize', function () {
    clearTimeout(timer);
    timer = setTimeout(function () { if (pb.clientWidth !== width) { width = pb.clientWidth; layout(); } else { drawMap(); if (placed) place(placed); } }, 150);
  });
  if (document.fonts && document.fonts.ready) document.fonts.ready.then(layout);
})();
