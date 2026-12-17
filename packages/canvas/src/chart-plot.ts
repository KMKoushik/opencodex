/** Layout and static SVG for opencodex-chart. Interaction reuses the same coordinates. */
type Point = number | { value: number; estimate?: boolean } | null;
type Series = {
  name: string;
  values: Point[];
  type?: 'line' | 'area' | 'bar';
  color?: string;
  axis?: 'left' | 'right';
  format?: 'usd' | ((value: number) => string);
};
export type ChartSpec = {
  labels: string[];
  series: Series[];
  stacked?: boolean;
  sparkline?: boolean;
  height?: number;
  legend?: boolean;
  estimateLabel?: string;
};

export function chartSeries(spec: ChartSpec) {
  return spec.series.map((s, i) => ({
    ...s,
    type: s.type ?? 'line',
    color: s.color ?? `var(--chart-${(i % 6) + 1})`,
    right: s.axis === 'right',
  }));
}
export type ChartSeries = ReturnType<typeof chartSeries>[number];

export const estimated = (p: Point | undefined) => typeof p === 'object' && p?.estimate;
export function valueOf(p: Point | undefined) {
  const value = typeof p === 'object' ? p?.value : p;
  return value != null && Number.isFinite(value) ? value : null;
}

// Don't initialize Intl on pages that don't use charts.
let numbers: Intl.NumberFormat, money: Intl.NumberFormat, compact: Intl.NumberFormat;
export function formatValue(series: Series, value: number, tick = false) {
  if (typeof series.format === 'function') return series.format(value);
  const usd = series.format === 'usd';
  numbers ??= new Intl.NumberFormat('en-US', { maximumSignificantDigits: 12 });
  compact ??= new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 2 });
  if (usd) money ??= new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD' });
  if (!tick && usd) return money.format(value);
  const text = tick && Math.abs(value) >= 1000 ? compact.format(value) : numbers.format(value);
  return usd ? `$${text}` : text;
}

let date: Intl.DateTimeFormat, fullDate: Intl.DateTimeFormat;
export function labelFor(label: string, full = false) {
  if (!/^\d{4}-\d\d-\d\d$/.test(label)) return label;
  date ??= new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', timeZone: 'UTC' });
  fullDate ??= new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeZone: 'UTC' });
  const time = Date.parse(label);
  return Number.isFinite(time) ? (full ? fullDate : date).format(time) : label;
}

function svg<K extends keyof SVGElementTagNameMap>(tag: K, attrs: Record<string, string | number>) {
  const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, String(value));
  return node;
}

// Positive and negative bars stack away from zero independently on each axis.
function layout(series: ChartSeries[], count: number, stacked: boolean) {
  const positive: number[] = [],
    negative: number[] = [];
  let min = 0,
    max = 0,
    integral = true;
  const rows = series.map((s) => {
    const points = Array.from({ length: count }, (_, i) => {
      const value = valueOf(s.values[i]);
      if (value === null) return null;
      let base = 0;
      if (stacked && s.type === 'bar') {
        const stack = value < 0 ? negative : positive;
        base = stack[i] ?? 0;
        stack[i] = base + value;
      }
      const end = base + value;
      min = Math.min(min, end);
      max = Math.max(max, end);
      integral &&= Number.isInteger(end);
      return { base, end };
    });
    return { s, points };
  });
  return { min, max, integral, rows };
}
type Axis = ReturnType<typeof layout>;

// Choose a shared grid (including zero) but independent, round steps. Prefer a little
// more or less density to wasting half the height on either scale.
function scale(axis: Axis, below: number, above: number) {
  const needed = Math.max(-axis.min / (below || 1), axis.max / (above || 1));
  const unit = 10 ** Math.floor(Math.log10(needed || 1));
  const step =
    [1, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10]
      .map((n) => n * unit)
      .find((n) => n >= needed && (!axis.integral || Number.isInteger(n))) ?? Math.ceil(needed);
  return {
    step,
    slack: axis.rows.length ? 1 - (axis.max - axis.min) / (step * (above + below)) : 0,
  };
}

function grid(left: Axis, right: Axis, target: number) {
  const negative = left.min < 0 || right.min < 0;
  const positive = !negative || left.max > 0 || right.max > 0;
  const options = [];
  for (let n = 1; n <= target + 1; n++) {
    for (let below = negative ? 1 : 0; below <= n - Number(positive); below++) {
      if ((!negative && below) || (!positive && below !== n)) continue;
      const a = scale(left, below, n - below);
      const b = scale(right, below, n - below);
      const cost = a.slack + b.slack + Math.abs(target - n) * 0.11;
      options.push({ n, below, cost, left: a.step, right: b.step });
    }
  }
  return options.sort((a, b) => a.cost - b.cost)[0]!;
}

const round = (x: number) => Math.round(x * 100) / 100;
const clamp = (x: number, min: number, max: number) => Math.max(min, Math.min(x, max));

export function drawChart(
  node: SVGSVGElement,
  width: number,
  spec: ChartSpec,
  series: ChartSeries[],
) {
  const { labels, sparkline, stacked = false } = spec;
  const count = labels.length;
  const height = Math.max(sparkline ? 24 : 120, spec.height ?? (sparkline ? 64 : 220));
  node.setAttribute('height', String(height));
  const drawing = document.createDocumentFragment();
  const top = sparkline ? 5 : 10;
  const bottom = height - (sparkline ? 5 : 28);
  const left = layout(
    series.filter((s) => !s.right),
    count,
    stacked,
  );
  const right = layout(
    series.filter((s) => s.right),
    count,
    stacked,
  );
  const ticks = grid(left, right, clamp(Math.round((bottom - top) / 40), 2, 5));
  const interval = (bottom - top) / ticks.n;
  const zero = bottom - interval * ticks.below;
  const y = (s: ChartSeries, v: number) =>
    round(zero - (v / (s.right ? ticks.right : ticks.left)) * interval);

  const ctx = document.createElement('canvas').getContext('2d')!;
  ctx.font = `12px ${getComputedStyle(node).fontFamily}`;
  const measure = (text: string) => Math.ceil(ctx.measureText(text).width) + 2;
  function label(text: string, x: number, y: number, anchor: string, fill?: string) {
    const tick = svg('text', { x, y, 'text-anchor': anchor, 'dominant-baseline': 'middle' });
    if (fill) tick.setAttribute('fill', fill);
    tick.textContent = text;
    drawing.append(tick);
  }
  function axisMargin(axis: Axis, step: number) {
    const s = axis.rows[0]?.s;
    if (!s || sparkline) return 5;
    const values = Array.from({ length: ticks.n + 1 }, (_, i) =>
      formatValue(s, (i - ticks.below) * step, true),
    );
    const size = Math.max(...values.map(measure));
    if (size + 10 > width * 0.3) return 5;
    const tint =
      left.rows.length && right.rows.length && axis.rows.length === 1
        ? `color-mix(in srgb, ${s.color} 65%, var(--text-secondary))`
        : undefined;
    values.forEach((v, i) =>
      label(
        v,
        s.right ? width - size : size,
        bottom - i * interval,
        s.right ? 'start' : 'end',
        tint,
      ),
    );
    return size + 10;
  }
  const start = axisMargin(left, ticks.left);
  const end = width - axisMargin(right, ticks.right);
  const bars = series.filter((s) => s.type === 'bar');
  const band = bars.length || count === 1;
  const stride = (end - start) / (band ? count : count - 1);
  const first = start + (band ? stride / 2 : 0);
  const x = (i: number) => round(first + stride * i);
  if (!sparkline) {
    for (let i = 0; i <= ticks.n; i++) {
      const at = Math.floor(bottom - interval * i) + 0.5;
      drawing.append(
        svg('line', {
          x1: start,
          x2: end,
          y1: at,
          y2: at,
          stroke: i === ticks.below ? 'var(--border-heavy)' : 'var(--border)',
        }),
      );
    }
    // Like Usage, anchor a regular cadence to the latest point. Check measured
    // widths too, so long categories and the clamped edge labels can't collide.
    const step = Math.ceil(64 / stride);
    let edge = width;
    for (let i = count - 1; i >= 0; i -= step) {
      const text = labelFor(labels[i]!);
      const half = measure(text) / 2;
      const at = clamp(x(i), half, width - half);
      if (at + half > edge) continue;
      label(text, at, height - 10, 'middle');
      edge = at - half - 16;
    }
  }

  // Batch all bars of a tint in one path. Keep subpixel coordinates even when
  // hundreds of points share a phone-width plot.
  const columns = stacked ? new Set(bars.map((s) => s.right)).size : bars.length;
  const group = Math.min(stride * 0.76, 44 * columns);
  const slot = group / (columns || 1);
  const barWidth = round(slot - (columns > 1 ? Math.min(2, slot * 0.14) : 0));
  const rows = [...left.rows, ...right.rows];
  for (const { s, points } of rows) {
    if (s.type !== 'bar') continue;
    const column = stacked ? Number(columns > 1 && s.right) : bars.indexOf(s);
    let solid = '',
      muted = '';
    points.forEach((p, i) => {
      if (!p || p.base === p.end) return;
      const a = round(x(i) - group / 2 + slot * (column + 0.5) - barWidth / 2);
      const b = round(a + barWidth);
      const base = y(s, p.base),
        cap = y(s, p.end);
      const r = stacked ? 0 : round(Math.min(3, barWidth / 3, Math.abs(base - cap)));
      const corner = round(cap + Math.sign(base - cap) * r);
      const d = r
        ? `M${a} ${base}V${corner}Q${a} ${cap} ${round(a + r)} ${cap}H${round(b - r)}Q${b} ${cap} ${b} ${corner}V${base}Z`
        : `M${a} ${base}V${cap}H${b}V${base}Z`;
      if (estimated(s.values[i])) muted += d;
      else solid += d;
    });
    if (solid) drawing.append(svg('path', { d: solid, fill: s.color, opacity: 0.88 }));
    if (muted) drawing.append(svg('path', { d: muted, fill: s.color, opacity: 0.42 }));
  }
  for (const { s, points } of rows) {
    if (s.type === 'bar') continue;
    let d = '',
      area = '',
      from = 0;
    points.forEach((p, i) => {
      if (!p) return;
      if (!points[i - 1]) from = i;
      const point = `${x(i)} ${y(s, p.end)}`;
      d += `${i === from ? 'M' : 'L'}${point}`;
      if (s.type === 'area') area += `${i === from ? `M${x(i)} ${zero}` : ''}L${point}`;
      if (!points[i + 1]) {
        if (i === from)
          drawing.append(svg('circle', { cx: x(i), cy: y(s, p.end), r: 2.5, fill: s.color }));
        if (area) area += `V${zero}Z`;
      }
    });
    if (area) drawing.append(svg('path', { d: area, fill: s.color, opacity: 0.15 }));
    drawing.append(
      svg('path', {
        d,
        fill: 'none',
        stroke: s.color,
        'stroke-width': 2,
        'stroke-linecap': 'round',
        'stroke-linejoin': 'round',
      }),
    );
  }

  const cursor = svg('g', { visibility: 'hidden' });
  const highlight = bars.length ? Math.min(stride, group + 6) : 0;
  if (highlight)
    cursor.append(
      svg('rect', {
        x: -highlight / 2,
        y: top,
        width: highlight,
        height: bottom - top,
        rx: 3,
        fill: 'var(--hover)',
      }),
    );
  if (bars.length !== series.length)
    cursor.append(
      svg('line', {
        y1: top,
        y2: bottom,
        stroke: 'var(--text-tertiary)',
        'stroke-dasharray': '3 3',
      }),
    );
  const dots = series
    .filter((s) => s.type !== 'bar')
    .map((s) => {
      const dot = svg('circle', {
        r: 4,
        fill: s.color,
        stroke: 'var(--surface)',
        'stroke-width': 2,
      });
      cursor.append(dot);
      return { s, dot };
    });
  drawing.append(cursor);
  node.replaceChildren(drawing);
  return {
    nearest: (at: number) => clamp(Math.round((at - first) / stride), 0, count - 1),
    hide: () => cursor.setAttribute('visibility', 'hidden'),
    show(i: number) {
      cursor.setAttribute('visibility', 'visible');
      cursor.setAttribute('transform', `translate(${x(i)} 0)`);
      for (const { s, dot } of dots) {
        const value = valueOf(s.values[i]);
        dot.style.display = value === null ? 'none' : '';
        if (value !== null) dot.setAttribute('cy', String(y(s, value)));
      }
      return { x: x(i), gap: 12 + highlight / 2 };
    },
  };
}
