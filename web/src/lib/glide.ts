/**
 * Whole pages sliding past each other. The browser's own animations move them, on the compositor,
 * and not `motion`: that one takes the transform of everything around a `layout` or `layoutId`
 * element back to the main thread each time it measures one, in the middle of a slide too.
 */

/** The spring of `glide` (lib/motion.ts). The rest limits are in percent of a page. */
export const GLIDE = { stiffness: 240, damping: 28, mass: 1, restDelta: 0.05, restSpeed: 1 };

/** Where a page stands, in percent of its height (0: in the frame), and its speed per second. */
export interface Place {
  at: number;
  speed: number;
}

const rate = GLIDE.damping / (2 * GLIDE.mass);
const wave = Math.sqrt(GLIDE.stiffness / GLIDE.mass - rate * rate);

/** Where the spring that pulls a page from `from` to `to` has it after `t` seconds. */
export function placeAt(from: Place, to: number, t: number): Place {
  const x = from.at - to;
  const b = (from.speed + rate * x) / wave;
  const [cos, sin, fade] = [Math.cos(wave * t), Math.sin(wave * t), Math.exp(-rate * t)];
  return { at: to + fade * (x * cos + b * sin), speed: fade * ((b * wave - rate * x) * cos - (x * wave + rate * b) * sin) };
}

const STEP = 1 / 60;
/** The way from `from` to `to`, one place for each `STEP`; the last one is `to` itself. */
export function wayTo(from: Place, to: number): number[] {
  const way = [from.at];
  for (let i = 1; i < 120; i++) {
    const { at, speed } = placeAt(from, to, i * STEP);
    if (Math.abs(at - to) <= GLIDE.restDelta && Math.abs(speed) <= GLIDE.restSpeed) break;
    way.push(at);
  }
  return [...way, to];
}

const moving = new Set<Glider>();
let waiting: (() => void)[] = [];

/** Resolves once no page slides: for what can wait, so that it takes no time from the slide. */
export const pagesStill = () => (moving.size === 0 ? Promise.resolve() : new Promise<void>((done) => waiting.push(done)));

function settled(g: Glider) {
  if (!moving.delete(g) || moving.size > 0) return;
  const now = waiting;
  waiting = [];
  for (const done of now) done();
}

const transform = (at: number) => `translateY(${at}%)`;
/** The end of an animation is only told when a frame is drawn: never in a tab that was put away. */
const LATE_MS = 400;

/** Moves one page. It always stands where `go` sent it last; the animation only shows the way. */
export class Glider {
  private readonly el: HTMLElement;
  private to: number;
  private run: { from: Place; animation: Animation; late: number } | null = null;
  private onRest: (() => void) | undefined;

  constructor(el: HTMLElement, at: number) {
    this.el = el;
    this.to = at;
  }

  /** Calls `onRest` when it is there, never at once. Sent elsewhere on its way it turns smoothly. */
  go(to: number, instant: boolean, onRest?: () => void) {
    this.onRest = onRest;
    if (this.run && this.to === to && !instant) return;
    const from = this.place();
    this.halt();
    this.to = to;
    // At rest there is no transform: it would hold what is `position: fixed` inside.
    this.el.style.transform = to === 0 ? "" : transform(to);
    if (instant || from.at === to) {
      settled(this);
      queueMicrotask(() => !this.run && this.onRest === onRest && onRest?.());
      return;
    }
    const way = wayTo(from, to);
    const duration = (way.length - 1) * STEP * 1000;
    const animation = this.el.animate(
      way.map((at) => ({ transform: transform(at) })),
      { duration },
    );
    const end = () => {
      this.halt();
      settled(this);
      this.onRest?.();
    };
    animation.onfinish = end;
    this.run = { from, animation, late: window.setTimeout(end, duration + LATE_MS) };
    moving.add(this);
  }

  /** The page is gone. */
  stop() {
    this.onRest = undefined;
    this.halt();
    settled(this);
  }

  private place(): Place {
    if (!this.run) return { at: this.to, speed: 0 };
    return placeAt(this.run.from, this.to, Number(this.run.animation.currentTime ?? 0) / 1000);
  }

  private halt() {
    if (!this.run) return;
    window.clearTimeout(this.run.late);
    this.run.animation.onfinish = null;
    this.run.animation.cancel();
    this.run = null;
  }
}
