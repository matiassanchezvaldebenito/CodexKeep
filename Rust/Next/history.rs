//! GDI chat history. All coordinates and font sizes are logical DC units.
use std::ops::Range;
use std::sync::Arc;
type H = isize;
#[repr(C)]
struct Rect(i32, i32, i32, i32);
#[link(name = "gdi32")]
extern "system" {
    fn CreateFontW(
        h: i32,
        w: i32,
        e: i32,
        o: i32,
        weight: i32,
        i: u32,
        u: u32,
        s: u32,
        c: u32,
        a: u32,
        b: u32,
        q: u32,
        p: u32,
        name: *const u16,
    ) -> H;
    fn SelectObject(dc: H, obj: H) -> H;
    fn DeleteObject(obj: H) -> i32;
    fn SaveDC(dc: H) -> i32;
    fn RestoreDC(dc: H, n: i32) -> i32;
    fn IntersectClipRect(dc: H, l: i32, t: i32, r: i32, b: i32) -> i32;
    fn GetTextExtentExPointW(
        dc: H,
        s: *const u16,
        len: i32,
        max: i32,
        fit: *mut i32,
        dx: *mut i32,
        size: *mut i32,
    ) -> i32;
    fn SetTextColor(dc: H, c: u32) -> u32;
    fn SetBkMode(dc: H, m: i32) -> i32;
    fn TextOutW(dc: H, x: i32, y: i32, s: *const u16, n: i32) -> i32;
    fn SetDCBrushColor(dc: H, c: u32) -> u32;
    fn GetStockObject(i: i32) -> H;
    fn RoundRect(dc: H, l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn FillRect(dc: H, r: &Rect, brush: H) -> i32;
}
const BG: u32 = 0x312620;
const USER: u32 = 0x45332a;
const CODE: u32 = 0x281d17;
const BLUE: u32 = 0xffc9a4;
const INK: u32 = 0xfbf2ed;
const LINE: u32 = 0x5f4c41;
const SEL: u32 = 0xcf8358;
const NORMAL: usize = 0;
const BOLD: usize = 1;
const HEAD: usize = 2;
const MONO: usize = 3;
const CELL: usize = 4;
const LABEL: usize = 5;
const LINK: usize = 6;
const INLINE: usize = 7;
const ROW: i32 = 21;

#[derive(Default)]
struct Fonts([H; 8]);
impl Fonts {
    unsafe fn choose(&mut self, dc: H, f: usize) {
        if self.0[f] == 0 {
            let mono = matches!(f, MONO | INLINE);
            let name: Vec<_> = if mono { "Consolas\0" } else { "Segoe UI\0" }
                .encode_utf16()
                .collect();
            let size = match f {
                HEAD => 16,
                MONO | INLINE | CELL | LABEL => 13,
                _ => 14,
            };
            let weight = if matches!(f, BOLD | HEAD | LABEL) {
                600
            } else {
                400
            };
            self.0[f] = CreateFontW(
                -size,
                0,
                0,
                0,
                weight,
                0,
                (f == LINK) as u32,
                0,
                1,
                0,
                0,
                5,
                0,
                name.as_ptr(),
            );
        }
        SelectObject(dc, self.0[f]);
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        for &h in &self.0 {
            if h != 0 {
                unsafe {
                    DeleteObject(h);
                }
            }
        }
    }
}
struct Span {
    x: i32,
    y: i32,
    range: Range<usize>,
    font: usize,
    url: Option<Arc<str>>,
}
struct Panel {
    rect: Rect,
    color: u32,
}
#[derive(Default)]
struct Layout {
    chars: Vec<u16>,
    // Cumulative widths from GDI, aligned with chars. Restarted at each span.
    widths: Vec<i32>,
    spans: Vec<Span>,
    panels: Vec<Panel>,
    height: i32,
    width: i32,
}
#[derive(Default)]
pub struct History {
    messages: Vec<(bool, String)>,
    layout: Layout,
    fonts: Fonts,
    anchor: usize,
    caret: usize,
}

fn cells(line: &str) -> Vec<&str> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect()
}
fn table(header: &str, divider: &str) -> bool {
    if !header.contains('|') || !divider.contains('|') {
        return false;
    }
    let c = cells(divider);
    c.len() <= 10
        && c.len() == cells(header).len()
        && c.iter().all(|s| {
            let s = s.strip_prefix(':').unwrap_or(s);
            let s = s.strip_suffix(':').unwrap_or(s);
            s.len() >= 2 && s.bytes().all(|b| b == b'-')
        })
}
fn host_ok(host: &str) -> bool {
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    // Browsers can reinterpret abbreviated, octal or hexadecimal IPv4 forms.
    let last = host.rsplit('.').next().unwrap_or_default();
    if last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .or_else(|| last.strip_prefix("0X"))
            .is_some_and(|v| v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return false;
    }
    host.len() <= 253
        && host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub(crate) fn web(url: &str) -> bool {
    // Require visible ASCII. International hosts use their ASCII IDNA form
    // and non-ASCII paths can be percent-encoded. Never decode the authority.
    if !url.bytes().all(|b| {
        b.is_ascii_graphic()
            && !matches!(
                b,
                b'\\' | b'"' | b'<' | b'>' | b'|' | b'^' | b'{' | b'}' | 96
            )
    }) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let port = if let Some(ip) = authority.strip_prefix('[') {
        let Some((ip, tail)) = ip.split_once(']') else {
            return false;
        };
        if ip.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        tail
    } else {
        let (host, tail) = authority.split_at(authority.find(':').unwrap_or(authority.len()));
        if !host_ok(host) {
            return false;
        }
        tail
    };
    if !port.is_empty()
        && !port.strip_prefix(':').is_some_and(|p| {
            p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n != 0)
        })
    {
        return false;
    }
    url.split('%').skip(1).all(|part| {
        part.get(..2)
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .is_some_and(|b| !b.is_ascii_control() && b != b'\\' && b != b'"')
    })
}

fn token(s: &str, base: usize) -> Option<(usize, &str, usize, Option<Arc<str>>)> {
    if let Some(rest) = s.strip_prefix('`') {
        let i = rest.find('`')?;
        return (i > 0).then_some((i + 2, &rest[..i], INLINE, None));
    }
    if let Some(rest) = s.strip_prefix("**") {
        let i = rest.find('*')?;
        return (i > 0 && rest[i..].starts_with("**")).then_some((
            i + 4,
            &rest[..i],
            if base == HEAD { HEAD } else { BOLD },
            None,
        ));
    }
    let rest = s.strip_prefix('[')?;
    let i = rest.find(']')?;
    if i == 0 {
        return None;
    }
    let url = rest[i + 1..].strip_prefix('(')?.split_once(')')?.0;
    let n = i + url.len() + 4;
    if web(url) {
        Some((n, &rest[..i], LINK, Some(Arc::from(url))))
    } else {
        Some((n, &s[..n], base, None))
    }
}

struct Flow<'a> {
    dc: H,
    fonts: &'a mut Fonts,
    l: &'a mut Layout,
    left: i32,
    right: i32,
    x: i32,
    y: i32,
}
impl Flow<'_> {
    fn line(&mut self) {
        self.x = self.left;
        self.y += ROW;
    }
    fn sep(&mut self, c: u8) {
        self.l.chars.push(c as u16);
        self.l.widths.push(0)
    }
    fn panel(&mut self, rect: Rect, color: u32) {
        self.l.panels.push(Panel { rect, color })
    }
    fn markdown(&mut self, mut s: &str, font: usize) {
        let mut i = 0;
        while i < s.len() {
            if matches!(s.as_bytes()[i], b'`' | b'*' | b'[') {
                if let Some((n, label, f, url)) = token(&s[i..], font) {
                    self.run(&s[..i], font, None);
                    self.run(label, f, url);
                    s = &s[i + n..];
                    i = 0;
                    continue;
                }
            }
            i += 1
        }
        self.run(s, font, None)
    }
    fn run(&mut self, s: &str, font: usize, url: Option<Arc<str>>) {
        if s.is_empty() {
            return;
        }
        let l = &mut self.l;
        let mut start = l.chars.len();
        l.chars.extend(s.encode_utf16());
        let end = l.chars.len();
        l.widths.resize(end, 0);
        unsafe { self.fonts.choose(self.dc, font) }
        // Bound each GDI call even for single-line logs.
        while start < end {
            let mut limit = (start + 4096).min(end);
            if limit < end && low(l.chars[limit]) {
                limit -= 1
            }
            let mut size = [0i32; 2];
            let ok = unsafe {
                GetTextExtentExPointW(
                    self.dc,
                    l.chars[start..].as_ptr(),
                    (limit - start) as i32,
                    i32::MAX,
                    std::ptr::null_mut(),
                    l.widths[start..].as_mut_ptr(),
                    size.as_mut_ptr(),
                )
            };
            if ok == 0 {
                for (i, w) in l.widths[start..limit].iter_mut().enumerate() {
                    *w = (i as i32 + 1) * 8
                }
            }
            let mut offset = 0;
            while start < limit {
                let room = self.right - self.x;
                let mut stop =
                    start + l.widths[start..limit].partition_point(|w| *w - offset <= room);
                if stop < limit {
                    if low(l.chars[stop]) && stop > start {
                        stop -= 1
                    }
                    if let Some(space) = l.chars[start..stop].iter().rposition(|&c| c == 32) {
                        stop = start + space + 1;
                    } else if self.x > self.left {
                        self.x = self.left;
                        self.y += ROW;
                        continue;
                    } else if stop == start {
                        stop += 1;
                        if stop < limit && low(l.chars[stop]) {
                            stop += 1
                        }
                    }
                }
                let next = l.widths[stop - 1];
                for w in &mut l.widths[start..stop] {
                    *w -= offset
                }
                l.spans.push(Span {
                    x: self.x,
                    y: self.y,
                    range: start..stop,
                    font,
                    url: url.clone(),
                });
                self.x += next - offset;
                offset = next;
                start = stop;
                if stop < limit {
                    self.x = self.left;
                    self.y += ROW
                }
            }
        }
    }
    fn message(&mut self, user: bool, s: &str) {
        let width = self.l.width;
        self.y += 4;
        let top = self.y;
        let lines: Vec<_> = s.split('\n').collect();
        if user || lines.len() > 501 || s.encode_utf16().count() > 48000 {
            let first = self.l.spans.len();
            if user {
                self.left = 33;
                self.right = width - 9;
                self.y += 5
            }
            self.x = self.left;
            for (i, line) in lines.iter().enumerate() {
                if i > 0 {
                    self.sep(b'\n')
                }
                self.run(line, NORMAL, None);
                self.line();
            }
            if user {
                self.y += 5;
                let spans = &mut self.l.spans[first..];
                let right = spans
                    .iter()
                    .map(|p| p.x + self.l.widths[p.range.end - 1])
                    .max()
                    .unwrap_or(33);
                let shift = (width - 9 - right).max(0);
                for p in spans {
                    p.x += shift
                }
                self.panel(Rect(24 + shift, top, width, self.y), USER)
            }
            self.y += 4;
            return;
        }
        let mut gap = false;
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i].trim_end();
            i += 1;
            if line.is_empty() {
                gap = true;
                continue;
            }
            if self.y > top {
                self.sep(b'\n');
                if gap {
                    self.sep(b'\n')
                }
            }
            self.y += if gap { 7 } else { 1 };
            gap = false;
            self.left = 0;
            self.x = 0;
            self.right = width;
            if line.starts_with("```") {
                let y = self.y;
                self.y += 8;
                self.left = 8;
                self.x = 8;
                self.right -= 8;
                let start = i;
                while i < lines.len() && !lines[i].starts_with("```") {
                    if i > start {
                        self.sep(b'\n')
                    }
                    self.run(lines[i], MONO, None);
                    self.line();
                    i += 1;
                }
                i += 1;
                self.y += 8;
                self.panel(Rect(0, y, width, self.y), CODE);
            } else if i < lines.len() && table(line, lines[i]) {
                let mut rows = vec![cells(line)];
                i += 1;
                while i < lines.len() && lines[i].contains('|') {
                    let row = cells(lines[i]);
                    rows.push(if row.len() > 10 { vec![lines[i]] } else { row });
                    i += 1;
                }
                let n = rows.iter().map(Vec::len).max().unwrap() as i32;
                for (k, row) in rows.iter().enumerate() {
                    if k > 0 {
                        self.sep(b'\n')
                    }
                    let y = self.y;
                    let mut bottom = y;
                    for (j, cell) in row.iter().enumerate() {
                        if j > 0 {
                            self.sep(b'\t')
                        }
                        let j = j as i32;
                        self.left = width * j / n + 5;
                        self.right = width * (j + 1) / n - 5;
                        self.x = self.left;
                        self.y = y + 3;
                        self.markdown(cell, if k == 0 { LABEL } else { CELL });
                        bottom = bottom.max(self.y + ROW + 3);
                    }
                    if k == 0 {
                        self.panel(Rect(0, y, width, bottom), CODE)
                    }
                    self.panel(Rect(0, bottom, width, bottom + 1), LINE);
                    self.y = bottom + 1;
                }
            } else {
                let level = line.bytes().take_while(|&c| c == b'#').count();
                if (1..=6).contains(&level) && line[level..].starts_with(' ') {
                    self.markdown(&line[level + 1..], if level < 3 { HEAD } else { BOLD })
                } else if line.starts_with("- ") || line.starts_with("* ") {
                    self.run("•  ", NORMAL, None);
                    self.markdown(&line[2..], NORMAL)
                } else {
                    self.markdown(line, NORMAL)
                }
                self.line();
            }
        }
        self.y += 4;
    }
}
fn low(c: u16) -> bool {
    (0xdc00..=0xdfff).contains(&c)
}
unsafe fn fill(dc: H, rect: Rect, color: u32) {
    SetDCBrushColor(dc, color);
    FillRect(dc, &rect, GetStockObject(18));
}
impl History {
    pub fn set(&mut self, messages: Vec<(bool, String)>) {
        if self.messages == messages {
            return;
        }
        self.messages = messages;
        self.layout = Layout::default();
        self.clear()
    }
    pub fn text(&self) -> String {
        self.messages
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    pub unsafe fn height(&mut self, dc: H, width: i32) -> i32 {
        let width = width.max(48);
        if self.layout.width != width {
            let saved = SaveDC(dc);
            if saved == 0 {
                return 0;
            }
            let mut l = Layout {
                width,
                ..Default::default()
            };
            let mut f = Flow {
                dc,
                fonts: &mut self.fonts,
                l: &mut l,
                left: 0,
                right: width,
                x: 0,
                y: 0,
            };
            for (i, (user, s)) in self.messages.iter().enumerate() {
                f.left = 0;
                f.right = width;
                f.x = 0;
                if i > 0 {
                    f.sep(b'\n');
                    f.sep(b'\n')
                }
                let normalized = s
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .replace('\t', "    ");
                f.message(*user, &normalized);
            }
            f.l.height = f.y;
            // Cells are laid out column by column. Keep the text in copy order.
            l.spans.sort_by_key(|p| (p.y, p.x));
            RestoreDC(dc, saved);
            self.layout = l;
        }
        self.layout.height
    }
    fn visible(&self, top: i32, bottom: i32) -> &[Span] {
        let s = &self.layout.spans;
        &s[s.partition_point(|p| p.y + ROW <= top)..s.partition_point(|p| p.y < bottom)]
    }
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
    pub fn selected(&self) -> String {
        String::from_utf16_lossy(&self.layout.chars[self.selection()])
    }
    pub fn clear(&mut self) {
        self.anchor = 0;
        self.caret = 0
    }
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.layout.chars.len()
    }
    pub fn begin(&mut self, x: i32, y: i32) {
        self.drag(x, y);
        self.anchor = self.caret
    }
    pub fn drag(&mut self, x: i32, y: i32) {
        let l = &self.layout;
        let spans = self.visible(y, y + 1);
        let Some(p) = spans
            .iter()
            .min_by_key(|p| (p.x - x).max(x - p.x - l.widths[p.range.end - 1]).max(0))
        else {
            let i = l.spans.partition_point(|p| p.y < y);
            self.caret = if i == 0 {
                0
            } else if i == l.spans.len() {
                l.chars.len()
            } else {
                l.spans[i - 1].range.end
            };
            return;
        };
        let w = &l.widths[p.range.clone()];
        let mut n = w.partition_point(|v| *v <= x - p.x);
        if n < w.len() && x - p.x > (w[n] + if n == 0 { 0 } else { w[n - 1] }) / 2 {
            n += 1
        }
        if n < w.len() && low(l.chars[p.range.start + n]) {
            n += 1
        }
        self.caret = p.range.start + n
    }
    pub fn hit(&self, x: i32, y: i32) -> Option<String> {
        self.visible(y, y + 1)
            .iter()
            .find(|p| x >= p.x && x < p.x + self.layout.widths[p.range.end - 1])?
            .url
            .as_ref()
            .map(|u| u.to_string())
    }
    pub unsafe fn draw(&mut self, dc: H, x: i32, y: i32, width: i32, height: i32, scroll: i32) {
        if width <= 0 || height <= 0 {
            return;
        }
        self.height(dc, width);
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        IntersectClipRect(dc, x, y, x + width, y + height);
        SetBkMode(dc, 1);
        fill(dc, Rect(x, y, x + width, y + height), BG);
        SelectObject(dc, GetStockObject(18));
        SelectObject(dc, GetStockObject(8));
        let dy = y - scroll;
        let panels = &self.layout.panels;
        for panel in &panels[panels.partition_point(|p| p.rect.3 <= scroll)..] {
            let Rect(a, b, c, d) = panel.rect;
            if b >= scroll + height {
                break;
            }
            if panel.color == USER {
                SetDCBrushColor(dc, USER);
                RoundRect(dc, x + a, dy + b, x + c, dy + d, 18, 18);
            } else {
                fill(dc, Rect(x + a, dy + b, x + c, dy + d), panel.color)
            }
        }
        let sel = self.selection();
        let mut font = None;
        let spans = self.visible(scroll, scroll + height);
        // Borrow the font cache separately from the measured layout.
        let l = &self.layout;
        for p in spans {
            let px = x + p.x;
            let py = dy + p.y;
            let w = &l.widths[p.range.clone()];
            if p.font == INLINE {
                fill(dc, Rect(px, py, px + w[w.len() - 1], py + ROW), CODE)
            }
            let a = sel.start.max(p.range.start);
            let b = sel.end.min(p.range.end);
            if a < b {
                let left = if a == p.range.start {
                    0
                } else {
                    l.widths[a - 1]
                };
                fill(dc, Rect(px + left, py, px + l.widths[b - 1], py + ROW), SEL)
            }
            if font != Some(p.font) {
                SelectObject(dc, self.fonts.0[p.font]);
                SetTextColor(
                    dc,
                    if matches!(p.font, INLINE | LINK) {
                        BLUE
                    } else {
                        INK
                    },
                );
                font = Some(p.font)
            }
            TextOutW(
                dc,
                px,
                py + 1,
                l.chars[p.range.clone()].as_ptr(),
                p.range.len() as i32,
            );
        }
        RestoreDC(dc, saved);
    }
}
