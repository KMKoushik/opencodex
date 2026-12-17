import {
  chartSeries,
  drawChart,
  estimated,
  formatValue,
  labelFor,
  valueOf,
  type ChartSeries,
  type ChartSpec,
} from './chart-plot';

const STYLE = `
:host{display:block;min-width:0;font:12px/1.4 var(--font-sans);color:var(--text-secondary)}
*{box-sizing:border-box}
.legend{display:flex;flex-wrap:wrap;align-items:center;gap:0 16px;margin-bottom:6px}
.legend:empty{display:none}
button,.key{display:inline-flex;align-items:center;gap:6px;max-width:100%;overflow-wrap:anywhere}
button{background:none;color:inherit;cursor:pointer;text-align:left;font:inherit;border:0;border-radius:5px;min-height:28px;padding:0}
button[aria-pressed=false]{color:var(--text-tertiary);text-decoration:line-through}
button[aria-pressed=false] i{opacity:.3}
@media(hover:hover){button:hover{color:var(--text)}}
@media(pointer:coarse){button{min-height:44px}}
button:focus-visible,.plot:focus-visible{outline:2px solid var(--accent);outline-offset:2px}
i{display:block;flex:none;width:10px;height:10px;border-radius:3px}
i.line{width:14px;height:3px}
.key i{opacity:.42}
.plot{position:relative;touch-action:pan-y pinch-zoom;user-select:none;-webkit-user-select:none;cursor:crosshair;font-variant-numeric:tabular-nums}
svg{display:block;width:100%;pointer-events:none;font:12px var(--font-sans);fill:color-mix(in srgb,var(--text-tertiary) 65%,var(--text-secondary))}
.tip{position:absolute;z-index:2;pointer-events:none;width:max-content;padding:10px 12px;background:var(--elevated);border:1px solid var(--border-heavy);border-radius:10px;box-shadow:var(--card-shadow,0 3px 12px color-mix(in srgb,var(--text) 8%,transparent));overflow-wrap:anywhere}
.tip>div{display:flex;align-items:center;gap:7px;margin-top:5px}
.tip b{flex:none;max-width:60%;color:var(--text);font-weight:600;margin-left:auto}
.tip.narrow{padding:7px 8px}
.narrow>div{gap:5px}
.narrow i.line{width:10px}
.tip.compact{padding:4px 7px}
.compact>div{margin-top:1px}
`;

function swatch(s: ChartSeries) {
  const dot = document.createElement('i');
  dot.style.backgroundColor = s.color;
  if (s.type !== 'bar') dot.className = 'line';
  return dot;
}

/** Assign .spec from canvas.data, or use a JSON `spec` attribute on static pages. */
export function defineChartElement() {
  if (customElements.get('opencodex-chart')) return;
  class OpenCodexChart extends HTMLElement {
    static observedAttributes = ['spec'];
    #legend = document.createElement('div');
    #plot = document.createElement('div');
    #svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    #tip = document.createElement('div');
    #spec?: ChartSpec;
    #newSpec = false;
    #series: ChartSeries[] = [];
    #hidden = new Set<ChartSeries>();
    #drawing?: ReturnType<typeof drawChart>;
    #active = -1;
    #frame = 0;
    #width = 0;
    #resize = new ResizeObserver(([entry]) => {
      if (entry && this.#width !== Math.floor(entry.contentRect.width)) {
        this.#width = Math.floor(entry.contentRect.width);
        this.#schedule();
      }
    });

    constructor() {
      super();
      const style = document.createElement('style');
      style.textContent = STYLE;
      this.#legend.className = 'legend';
      this.#plot.className = 'plot';
      this.#plot.setAttribute('role', 'slider');
      this.#plot.setAttribute('aria-valuemin', '0');
      this.#plot.setAttribute(
        'aria-description',
        'Use the arrow keys to inspect values. Escape dismisses the tooltip.',
      );
      this.#svg.setAttribute('aria-hidden', 'true');
      this.#tip.setAttribute('aria-hidden', 'true');
      this.#tip.hidden = true;
      this.#plot.append(this.#svg, this.#tip);
      this.attachShadow({ mode: 'open' }).append(style, this.#legend, this.#plot);
      this.#plot.addEventListener('pointermove', this.#pointer);
      this.#plot.addEventListener('pointerdown', this.#pointer);
      this.#plot.addEventListener('pointercancel', this.#hide);
      this.#plot.addEventListener('pointerleave', (e) => {
        if (e.pointerType !== 'touch') this.#hide();
      });
      this.#plot.addEventListener('focus', () => {
        if (this.#active < 0) this.#show(0);
      });
      this.#plot.addEventListener('blur', this.#hide);
      this.#plot.addEventListener('keydown', (e) => {
        const last = (this.#spec?.labels.length ?? 0) - 1;
        const index = Number(this.#plot.getAttribute('aria-valuenow'));
        switch (e.key) {
          case 'Escape':
            this.#hide();
            break;
          case 'Home':
            this.#show(0);
            break;
          case 'End':
            this.#show(last);
            break;
          case 'ArrowUp':
          case 'ArrowRight':
            this.#show(Math.min(last, index + 1));
            break;
          case 'ArrowDown':
          case 'ArrowLeft':
            this.#show(Math.max(0, index - 1));
            break;
          default:
            return;
        }
        e.preventDefault();
      });
    }

    connectedCallback() {
      this.#resize.observe(this);
      if (this.#width) this.#schedule();
    }

    disconnectedCallback() {
      this.#resize.disconnect();
      cancelAnimationFrame(this.#frame);
      this.#frame = 0;
      this.#hide();
    }

    attributeChangedCallback(_name: string, _old: string | null, value: string | null) {
      this.spec = value ? JSON.parse(value) : undefined;
    }

    get spec() {
      return this.#spec;
    }

    set spec(spec: ChartSpec | undefined) {
      this.#spec = spec;
      this.#newSpec = true;
      this.#schedule();
    }

    #resetSeries(spec?: ChartSpec) {
      this.#newSpec = false;
      this.#hidden.clear();
      this.#series = spec ? chartSeries(spec) : [];
      this.#legend.replaceChildren();
      if (spec && (spec.legend ?? (!spec.sparkline && this.#series.length > 1))) {
        const dual = new Set(this.#series.map((s) => s.right)).size === 2;
        for (const s of this.#series) {
          const button = document.createElement('button');
          button.type = 'button';
          button.setAttribute('aria-pressed', 'true');
          const suffix = dual ? (s.right ? ' (right)' : ' (left)') : '';
          button.append(swatch(s), s.name + suffix);
          button.onclick = () => {
            if (!this.#hidden.delete(s)) {
              if (this.#hidden.size === this.#series.length - 1) return;
              this.#hidden.add(s);
            }
            button.setAttribute('aria-pressed', String(!this.#hidden.has(s)));
            this.#schedule();
          };
          this.#legend.append(button);
        }
        const estimates = this.#series.find((s) => s.values.some(estimated));
        if (estimates) {
          const key = document.createElement('span');
          key.className = 'key';
          key.append(swatch(estimates), spec.estimateLabel ?? 'Estimated');
          this.#legend.append(key);
        }
      }
    }

    #schedule() {
      this.#hide();
      this.#drawing = undefined;
      if (!this.isConnected || this.#frame) return;
      this.#frame = requestAnimationFrame(() => {
        this.#frame = 0;
        const spec = this.#spec;
        if (this.#newSpec) this.#resetSeries(spec);
        const visible = this.#series.filter((s) => !this.#hidden.has(s));
        if (!spec?.labels.length || !visible.length || this.#width < 16) {
          this.#plot.hidden = true;
          return;
        }
        this.#plot.hidden = false;
        this.#plot.tabIndex = 0;
        this.#plot.setAttribute(
          'aria-label',
          this.getAttribute('aria-label') ?? visible.map((s) => s.name).join(', '),
        );
        this.#plot.setAttribute('aria-valuemax', String(spec.labels.length - 1));
        this.#tip.className = spec.sparkline ? 'tip compact' : 'tip';
        this.#drawing = drawChart(this.#svg, this.#width, spec, visible);
        if (this.#plot.matches(':focus-visible')) this.#show(0);
        else this.#describe(0);
      });
    }

    #pointer = (e: PointerEvent) => {
      if (this.#drawing && e.isPrimary) this.#show(this.#drawing.nearest(e.offsetX));
    };

    #dismiss = (e: Event) => {
      if (!e.composedPath().includes(this.#plot)) this.#hide();
    };

    #hide = () => {
      if (this.#active < 0) return;
      this.#active = -1;
      this.#drawing?.hide();
      this.#tip.hidden = true;
      document.removeEventListener('pointerdown', this.#dismiss, true);
      document.removeEventListener('scroll', this.#hide, true);
    };

    #describe(index: number) {
      const label = labelFor(this.#spec!.labels[index]!, true);
      const parts = [label];
      this.#tip.replaceChildren(label);
      for (const s of this.#series) {
        if (this.#hidden.has(s)) continue;
        const point = s.values[index];
        const value = valueOf(point);
        const text = value === null ? '—' : formatValue(s, value);
        const name = s.name + (estimated(point) ? ' (estimate)' : '');
        parts.push(`${name}: ${text}`);
        const row = document.createElement('div');
        const number = document.createElement('b');
        number.textContent = text;
        row.append(swatch(s), name, number);
        this.#tip.append(row);
      }
      this.#plot.setAttribute('aria-valuenow', String(index));
      this.#plot.setAttribute('aria-valuetext', parts.join(', '));
    }

    #show(index: number) {
      if (!this.#drawing || index === this.#active) return;
      if (this.#active < 0) {
        document.addEventListener('pointerdown', this.#dismiss, true);
        document.addEventListener('scroll', this.#hide, true);
      }
      this.#active = index;
      const rect = this.#plot.getBoundingClientRect();
      const { x, gap } = this.#drawing.show(index);
      this.#describe(index);
      const tip = this.#tip;
      tip.hidden = false;
      const left = Math.max(0, -rect.left);
      const right = Math.min(rect.width, innerWidth - rect.left);
      const top = Math.max(0, -rect.top);
      const bottom = Math.min(rect.height, innerHeight - rect.top);
      const before = x - left > right - x;
      const room = before ? x - left - gap : right - x - gap;
      tip.classList.toggle('narrow', room < 190);
      tip.style.maxWidth = `${Math.min(right - left, Math.max(140, room))}px`;
      const w = tip.offsetWidth;
      const h = tip.offsetHeight;
      const at = before ? x - gap - w : x + gap;
      tip.style.left = `${Math.max(left, Math.min(at, right - w))}px`;
      const inset = this.#spec?.sparkline ? 4 : 20;
      const preferred = Math.min(top + inset, bottom - h);
      tip.style.top = `${Math.max(0, Math.min(rect.height - h, Math.max(top, preferred)))}px`;
    }
  }
  customElements.define('opencodex-chart', OpenCodexChart);
}
